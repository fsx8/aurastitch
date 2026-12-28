# Panobella Decision Log

A lightweight record of significant architectural decisions and findings. Each
entry: context, decision/finding, consequences. Append-only; never edit a
shipped entry's intent (supersede it with a new one instead).

---

## ADR-0001 — Root cause of recurring instability: automatic feature detection is a non-functional mock

- **Date:** 2026-08-06
- **Status:** Accepted (finding)
- **Tags:** core, alignment, quality

### Context

Bundle adjustment, warping, seams, blending, photometry, the desktop backend and
the UI were all in place, but the product could not make a real panorama from
real photographs. A review of the whole code base looked for the cause.

### Finding

The automatic alignment path has **never worked on real photographs**, and no
test could detect this because the entire image-fidelity test suite ran on
synthetic fixtures (10x5px solid-color PPMs) or the mock side-by-side backend.

**Root cause:** the feature detectors in
`crates/panobella-core/src/alignment/features.rs` (`detect_orb` :577,
`detect_akaze` :657, `detect_sift` :723 — the last literally calls AKAZE) are
mock grid-samplers. They place a keypoint every 32 pixels regardless of image
content and synthesize a descriptor from a fixed seed. A regular grid is
fundamentally unmatchable across two views of a scene, so feature matching
produces zero correspondences or garbage.

**Empirical proof (real-image harness stood up 2026-08-06):**

| Experiment | Result |
|---|---|
| `boat1-6.jpg` (OpenCV canonical benchmark, default thresholds) | 836px reprojection error, optimization did not converge, 7/15 pairs rejected as "blur/low-texture" (false positives) |
| `boat1-6.jpg` (relaxed thresholds) | 1171px error — worse; surviving matches were wrong |
| `prague1-2.jpg` (2 images) | 0 pairs matched |

The `boat` set is the de-facto standard benchmark handled by every stitcher.

**Contributing structural factors:**

- The default `stitch_images()` entry point (renamed
  `stitch_images_mock_only()` on 2026-11-08 so the mock routing is visible
  at the call site; `panobella-core/Cargo.toml`, `default = ["mock"]`)
  dispatches to a side-by-side compositor (`stitcher_mock.rs:78`) — no
  alignment, no BA, no warp, no seam.
- `panobella-pipeline`'s observation builder
  (`pipeline/src/lib.rs:2064-2120`) builds bundle-adjustment tracks *only* from
  manual control points; otherwise it returns empty tracks and BA runs on
  identity cameras. The `AlignmentPipeline` is never invoked from the
  pipeline/preview/engine/Tauri — only from the CLI `align` command and the test
  runner.
- `BaBackend::Noop` is the default at ~9/10 pipeline construction sites.
- All baselines are circular (produced by `--update-baseline` on the pipeline
  under test), so they detect drift, never correctness.

### Consequences

The work so far had hardened everything around a path that never ran end to
end, and no test used real photographs, so nothing showed it. Fixing detection
is the one change that makes the rest usable.

---

## ADR-0002 — Use OpenCV for feature detection + matching, feeding Panobella's own Rust downstream pipeline

- **Date:** 2026-08-06
- **Status:** Superseded by ADR-0034 (OpenCV removed)
- **Tags:** core, alignment, architecture
- **Supersedes:** the mock grid-based `FeatureExtractor` for real stitching
  (the mock is retained only for deterministic unit tests).

### Context

ADR-0001 established that real feature detection is required. Options
considered:

- **A. OpenCV features -> Rust pipeline** (chosen).
- **B. Pure-Rust feature detector** (e.g. implement ORB/AKAZE or adopt a crate).
  Preserves the Rust-first vision but is ~weeks of work with validation risk,
  delaying a working product.
- **C. Ship the full OpenCV backend (`stitcher_opencv.rs`) as default.** Works
  fast but means shipping "OpenCV's stitcher with a Panobella UI" — the
  existing Rust BA/warp/seam/blend would go unused, defeating the project's
  purpose.
- **D. Defer — build the harness first, decide later.**

### Decision

**Option A.** Add an OpenCV-backed `FeatureExtractor` implementation (real
AKAZE/ORB/SIFT detection + descriptor matching) behind the existing `opencv`
Cargo feature. Feed the resulting correspondences into `AlignmentPipeline`,
which converts them to control points that drive Panobella's **own** Rust
bundle adjustment, warping, seam finding, and blending. The `FeatureExtractor`
trait is the seam.

Concretely:

- Install OpenCV 4.x (`opencv@4` via Homebrew on macOS, keg-only alongside 5.x;
  the `opencv` Rust crate caps at 4.x).
- Implement `opencv_features::FeatureExtractor` (or equivalent) using
  `opencv::features2d::{AKAZE, ORB, SIFT}` + BF/FLANN matching, gated on
  `#[cfg(feature = "opencv")]`.
- Make `AlignmentPipeline` select the OpenCV extractor when the `opencv` feature
  is enabled; fall back to the mock grid detector only under the `mock` feature
  for deterministic unit tests.
- Keep the full-Rust downstream (BA in `ba.rs`, warp in `render/warp.rs`, seam,
  blend, photometric) as the reference path — OpenCV is used *only* for features.

### Consequences

- **Unblocks the product in days**, not weeks.
- Preserves the substantial existing Rust investment — the BA/warp/seam/blend
  code becomes load-bearing instead of dormant.
- Adds a native OpenCV dependency for real stitching. This is standard in the
  panorama domain (Hugin, OpenPano, and effectively PTGui all rely on it).
  Acceptable cost; documented for contributors.
- **Reversible:** if a pure-Rust detector is built later, swapping the
  `FeatureExtractor` impl is a clean, localized change. Pure-Rust detection
  remains a valid future milestone (Rust-first vision preserved, sequenced
  later).
  *(Update 2026-09: that milestone landed — the pure-Rust ORB detector
  (`alignment/features_orb.rs`, `FeatureDetector::OrbRust`) is now the
  default-build path; OpenCV remains the optional higher-quality option.)*
  *(Update 2026-10-18: reversed — the optional OpenCV feature was retired
  entirely, ADR-0034. The pure-Rust ORB is the single real detector path and
  the `cpgen:*` adapters are the sanctioned extension point for alternative
  detectors.)*
- The real-image regression harness (ADR-0001's tool) becomes the gate that
  verifies this fix and catches future feature regressions — it must be wired
  ungated into CI.

### Build notes

- The `opencv` Rust crate (0.92.x) supports OpenCV 3.2, 3.4, and 4.x only.
  OpenCV 5.x is rejected at build time. Use `opencv@4` (4.14.0) on macOS.
- The existing `stitcher_opencv.rs` (full OpenCV pipeline) is retained as a
  fallback/escape-hatch but is **not** the primary real path under this
  decision.

---

## ADR-0003 — Global camera estimation: Kabsch rotation averaging + focal sweep (validated on real photos)

- **Date:** 2026-08-06
- **Status:** Accepted (implemented, validated)
- **Tags:** core, alignment, ba, pipeline

### Context

After ADR-0002, real feature detection + matching worked (sub-pixel pairwise
residuals), but global camera estimation produced garbage on real photos:

- `alignment/initial_placement.rs::run_bundle_adjustment` was a 1-DOF yaw-only
  gradient-descent mock (`R[0][2].asin()`, learning rate 0.0001). It discarded
  almost all pairwise geometry.
- The real `ba.rs` solver (`solve_observations_v1`, Kabsch SVD over camera
  bearings + max-spanning-tree chaining) existed but was **orphaned** — never
  called from alignment.
- The pipeline's `compute_bundle_adjust` InProcess branch called
  `solve_observations_tracks_v2` (iterative LM), which starts from the
  pipeline's identity initial cameras and did not recover.

Measured on the canonical OpenCV `boat1-6.jpg` benchmark (downscaled to 768px):

| Path | Reprojection error | Converged |
|---|---|---|
| Mock yaw BA (alignment, before) | 1135px | no |
| V2 iterative solver (pipeline InProcess, before) | 243px | yes |
| V1 Kabsch solver, wired in | 77px | yes |
| V1 Kabsch + focal sweep | **1.09px** (alignment), **3.8px** (pipeline) | yes |

### Decision

1. `alignment::run_bundle_adjustment` delegates to the real `ba.rs` solver.
2. Both the alignment path and the pipeline InProcess BA wrap the rotation-only
   Kabsch solver in a **focal sweep**: the shared focal length is searched over
   [0.4x, 2.5x] of the FOV-heuristic focal (coarse + fine grid) to minimize
   reprojection error. This is a poor-man's self-calibration of the single
   shared focal — necessary because Kabsch bearings are focal-sensitive and the
   project seeds focal from a ~50deg FOV heuristic.
3. The pipeline's InProcess branch converts `ObservationsV2` -> schema
   `ObservationsV1` and calls `solve_observations_tracks_v1` (Kabsch over
   track-pairs) + focal sweep, mapping the result back to `BundleResultV2`.
   The V2 iterative solver is bypassed for InProcess (it remains available for
   cases with good initial cameras / viewpoint / rig constraints).

### Consequences / validation

- The full chain (align -> render) now produces a coherent, correctly-aligned
  panorama on real photos (boat crop: luma mean 39, std 29, smooth horizontal
  variation). Previously it produced a black rectangle.
- The orphaned real `ba.rs` solver is now load-bearing.
- The focal sweep is a coarse 1D optimization (28 solver calls). For larger
  datasets this should be replaced by the V2 solver's joint focal+rotation
  refinement once V2 is fixed to initialize from Kabsch (or seeded with the
  Kabsch rotations). Tracked as follow-up.
  *(Done: V2 is now Kabsch-seeded via `pipeline::seed_rotations_from_kabsch`
  and runs opportunistically when self-calibration is requested or the sweep
  landed poorly.)*
- Known follow-up: the render places a non-360 panorama into a full 360x180
  equirectangular canvas, leaving large black borders around the content band.
  This is an output-FOV / auto-crop setting, not a geometry issue.
  *(Done: auto-framing via `panorama::compute_optimal_output` sets
  `editor.crop_rect` in `align` — see ADR-0004.)*

### Build note

- Requires the `opencv` feature (`cargo build -p panobella-cli --features
  opencv --release`) and OpenCV 4.x (`opencv@4` via Homebrew). The default
  (`mock`) feature build still uses the mock detectors for deterministic unit
  tests.

---

## ADR-0004 — Pipeline auto-aligns when no control points; framing stays in `align`

- **Date:** 2026-08-07
- **Status:** Accepted (implemented)
- **Tags:** pipeline, alignment, architecture

### Context

ADR-0001 noted a second structural problem beyond the mock detectors: the
pipeline's observation builder (`compute_observations_graph`) returned empty
tracks whenever a project had no manual control points, so the render/preview/
export path never ran alignment. This forced a separate `panobella align` step
and left the desktop preview non-functional on raw images.

### Decision

1. `compute_observations_graph` now runs `AlignmentPipeline` in-pipeline when
   the project has no control points, feeding the auto-derived control points +
   solved cameras into bundle adjustment. Render/preview/export therefore work
   on raw images end-to-end (validated: exporting a control-point-free boat
   project auto-aligns to ~1.1px and renders correctly).
2. Auto-alignment is gated on the `opencv` feature (mock grid detectors cannot
   match real photos, so under the default mock build it is a no-op and the
   existing warning fires). A new `opencv` feature was added to
   `panobella-pipeline`, and the cli/tests `opencv` features now enable it --
   previously the `cfg(not(opencv))` no-op stub was silently selected even in
   opencv CLI builds because the feature was not propagated.
3. **Auto-framing is deliberately NOT in the render path.** `align` computes
   `panorama::compute_optimal_output` and sets `editor.crop_rect` (ADR follow-up
   to ADR-0001). The render path reads `project_adjusted.editor.output_size()`
   for canvas setup and was left untouched: injecting auto-framing there would
   change output dimensions for every crop-less render and break the existing
   final-quality baselines (which supply cameras directly, have no control
   points, and expect full-canvas dimensions). Framing stays a property of the
   authored project (`align`), not the render.

### Consequences

- The end-to-end raw-image path is `align` (aligns + frames) then `export`
  (renders, auto-aligning again if needed). A raw `export` without a prior
  `align` auto-aligns correctly but trusts the project's editor framing (which
  defaults to a full-sphere canvas -- acceptable, not a correctness bug).
- The desktop preview path now auto-aligns under an opencv build; framing there
  is a future UI concern (the editor sets `crop_rect`).
- Follow-up (low priority): a one-shot `stitch` command or render-path
  auto-framing gated on a "was-auto-aligned" marker could give framed output
  from raw images in one step without breaking baselines.
  *(Done: the one-shot `stitch` command exists — `panobella-cli stitch -i
  imgs... --out pano.png` = align + auto-frame + export.)*


---

## ADR-0005 — Detection parallelism: deterministic by construction; `threads` 0 = auto becomes the default

Date: 2026-09-13.

### Context

`FeatureConfig.threads` was documented as "0 = auto" but every preset shipped
`threads: 1` ("Deterministic: single-threaded by default") and the pure-Rust
ORB never read the field. At full resolution that path dominated wall-clock:
profiling a 2-image 768px stitch showed ~80% of runtime inside
`detect_orb_real`, and inside it the O(N²) non-maximum suppression (every
candidate compared against every other candidate) scales quadratically with
texture density.

### Decision

1. The pure-Rust ORB honors `FeatureConfig.threads` for its per-level stages
   (FAST scan over rows, Harris over candidates, orientation+BRIEF over
   keypoints): `1` = sequential, `0` = auto (rayon global pool), `n > 1` =
   rayon pool. Non-max suppression stays sequential but buckets candidates
   into 3x3 spatial cells; any candidate within Chebyshev distance 1 lies in
   the same or an adjacent cell, so the bucketed sweep examines exactly the
   pairs the O(N²) sweep did — same decisions, same output order.
2. **Determinism is preserved by construction, not by thread pinning.** Every
   parallel stage computes each output element independently (no cross-thread
   reduction, no float reassociation) and collects in input order (rayon
   preserves order for indexed parallel iterators). Output is therefore
   bit-identical for any thread count; `parallel_detection_matches_sequential_bit_for_bit`
   pins this, and all six real-photo gate runs (3 datasets x 2 builds) plus a
   full-resolution stitch reproduce byte-identical renders.
3. Presets flip to `threads: 0` (auto). Explicitly serialized configs carrying
   `threads: 1` keep the sequential path. Per-job thread capping remains the
   batch runner's concern (it already manages rayon pools via
   `--inner-threads`/`--cpu-cap-threads`).

### Consequences

- Full-res detection (the previous wall) is now ~5-8x faster on the real-photo
  sets and scales with available cores; behavior with `RAYON_NUM_THREADS=1`
  remains correct and deterministic.
- The `threads: 1` escape hatch stays for debugging or resource-constrained
  hosts; it must not be presented as "more deterministic" — output is
  identical either way.

---

## ADR-0006 — Per-image pose editing writes `camera_solution.poses` (no per-image pose schema fields)

- **Date:** 2026-09-28
- **Status:** Accepted 
- **Tags:** pipeline, project-schema, desktop

### Context

The Image Parameters panel and the live Panorama Editor need manual
per-image yaw/pitch/roll editing. Verified state: `ProjectImageV1` has **no**
pose fields; solved poses live only in `camera_solution.poses`; when the
solution's inputs fingerprint matches, the render path skips bundle
adjustment and uses the stored poses verbatim
(`panobella-pipeline/src/lib.rs:6821-6828`); the fingerprint hashes control
points + image content hashes + viewpoint flags + lens groups + stereo +
metadata placement — structurally never poses
(`panobella-project/src/lib.rs:1381-1417`). Therefore adding pose fields to
images would be **silently ignored** at render whenever a matching solution
exists — the warm-cache-hides-regression hazard.

### Decision

`project_set_image_pose(image_id, yaw?, pitch?, roll?)` converts Euler
degrees → rotation matrix (shared utility, distinct from the `#[cfg(test)]`-only
yaw approximation) and writes directly into
`project.camera_solution.poses[image_id]`, leaving focal/lens/translation
untouched, marking dirty and pushing an undo snapshot. No schema change, no
fingerprint change: the existing skip path renders the edit with no re-solve,
and later align/optimize naturally seed from the edited poses
(`compute_observations_graph` copies solution poses into initial cameras,
`lib.rs:2219-2235`). The alternative — pose fields on images + fingerprint
extension — is rejected (duplicated state, re-created silent-ignore hazard).

### Consequences

- Pose edits are honored immediately by render/export and seed re-solves.
- Manual poses act as render state + re-solve
  seeds, not authoritative optimizer constraints; with non-empty
  `fixed_images` the pipeline bypasses the stored solution
  (`lib.rs:6798-6800`) so edits take effect on the next optimize (surfaced
  via ⓘ in the UI).
- The Euler↔matrix utilities are shared by Image Parameters display, the PE
  renderer overlays, and CP-marker placement.

---

## ADR-0007 — Panorama Editor live preview: WebGL2 per-pixel inverse-mapping port of the engine render loop

- **Date:** 2026-09-28
- **Status:** Accepted; shipped (live WebGL2 renderer landed with golden math fixtures + capability-probe fallback)
- **Tags:** desktop, render, gpu-preview

### Context

The Panorama Editor needs a live parametric renderer: the canvas is generated every frame from per-image poses × lens model × output projection × view transform × display mode. A "baked frame + CSS transforms" model cannot replicate this (pan is
a re-projection in most projections; per-image drag re-warps live). Key
verified fact: the engine's quality renderer is **already per-pixel inverse
mapping** (`final_render_quality.rs:1575-1688`) and every step in the render
direction is closed-form — output-pixel→bearing for all 13 projections
(`render/warp.rs:155-333`), bearing→source-pixel via radtan
(`lens/model.rs:288-304`); the iterative `undistort_radtan` is never needed
on this path. Only the Spherical case exists on GPU today
(`panobella-gpu/src/shaders/warp_sample.wgsl`).

### Decision

Build the PE live renderer as **WebGL2 in the webview**, a 1:1 port of the
engine inner loop, not an
independent approximation:

- Multi-pass: one fullscreen sample pass per visible image, one source
  texture bound per draw — texture-unit limits are never a constraint; VRAM
  is governed by bounded-res proxies + LRU budget. No atlas required.
- Engine's exact cull semantics reproduced (behind-camera, Mercator clamp,
  finite discs) — coverage parity.
- **View-local interactions (pan/zoom/recenter/roll-drag) never write
  project state**; project writes are debounced semantic actions
  (straighten/center-handle → `editor_set_rotation`; per-image drag →
  `project_set_image_pose`, ADR-0006).
- Linear-float pipeline: RGBA16F accumulation; 8-bit sources auto-decode via
  `SRGB8_ALPHA8`; >8-bit sources get a raw half-float payload variant of the
  preview seam; display transform (incl. OCIO LUT story) is the last pass.
- Blended mode is preview-grade (feather × mask × gains); multiband/fusion/localwarp/
  patches stay CPU/final-render and are shown via the settle path (engine
  frame cross-dissolve).
- Engine frames serve as: compatibility fallback (no WebGL2 / context loss),
  CI parity oracle (golden math fixtures + frame fixtures per projection ×
  lens, SSIM-gated), and settle path.
- WebGPU and GPU multiband porting are excluded; the native WGPU path
  (`panobella-wgpu-preview`) remains a later option with the same math.

### Consequences

- Parity with the engine is by construction (same formulas, fixture-tested);
  drift is caught in CI, never waived.
- First GPU implementation of 12 of 13 projections, view offsets, crop, and
  compression — new code, each formula already specified in Rust.
- The compat-mode floor keeps E4 and the milestone shippable under slippage.
- The `math/` TS module is a durable, WGPU-portable asset.

---

## ADR-0008 — Desktop window strategy: single OS window with in-app emulation for the Panorama Editor and Detail Viewer

- **Note:** since 2026-12-27 the default window is the Picture window
  (`epics/MAIN_WINDOW.md`); the Panorama Editor belongs to the old panels.
- **Date:** 2026-09-28
- **Status:** Accepted; shipped
- **Tags:** desktop, architecture, tauri

### Context

Panorama tools commonly use separate floating windows and a context-dependent macOS menu bar.
Tauri v2 supports multi-window, but the current shell runs additional OS
windows as **separate processes** (`services/launch.rs` re-executes the
binary; grants keyed per window via `WindowGrants.by_window`,
`ipc.rs:856`), so native PE/DV windows would mean duplicated engine sessions
and event-based state sync. The browser-mock harness, Playwright e2e suite,
and a11y tests assume a single window. The WebKitGTK work (smoke/distribution
policy) was still open, and multi-webview is where WebKitGTK is flakiest.

### Decision

One OS window. The Panorama Editor and Detail Viewer render as in-app
`PtWindow` frames (drag/resize/z-order/close, geometry persisted in
`workspaceLayout` v2), with content components window-host-agnostic so
native promotion is mechanical. Everything else that could be a window is
integrated: Control Points Table = bottom dock; Batch Stitcher =
main-window content surface; Lens/Camera Database + Preferences + About =
modal dialogs. The native menu bar is extended to the full command tree with
enablement driven by the command snapshot and emulated-window focus. Native PE/DV windows are left for later.

### Consequences

- The PE lives in one React tree with the sidebar panels — shared zustand
  state, no cross-window sync; the test harness stays valid.
- PE/DV cannot be moved to a second monitor (accepted).
- One native menu set: context sensitivity is enable/disable, not
  menu-set switching.

## ADR-0009 — Robust global solve: a boundary-triggered outlier-rescue pass for the focal sweep

Date: 2026-10-01 (AKAZE fullres focal-sweep failure, see
the CI notes).

### Context

The opencv (AKAZE) build's `real-boat-fullres` gate failed deterministically
at 46.381 px while every other build/dataset combination was healthy: the
focal sweep pinned its optimum at the range's upper boundary (10422.3 px =
2.5x the heuristic) with a pathological error. Diagnosis (per-pair stat
dumps): at native resolution AKAZE keys off the water's self-similar texture
and produces false pairs between NON-overlapping images (the strip's ends —
a zero-residual 2D-spread correspondence set and a near-collinear
horizon-only set). Per-pair ratio/inlier/RANSAC gates cannot reject either
class: each is self-consistent under the verification model. The false pairs
poison the global least-squares Kabsch solve; the focal sweep then escapes
to the boundary, where a huge focal minimizes the pixel cost of an
unsatisfiable constraint.

An earlier iteration added pair-level degeneracy guards (reject
near-collinear / identity-like inlier sets). It was REJECTED: the guards'
statistics are unreliable at small inlier counts (the dual-fisheye
integration fixture's legitimate 9-match single-point correspondence set
tripped them), they duplicated a job the global pass does better, and they
perturbed healthy solves (ORB fullres shifted). matching.rs is untouched by
this ADR.

### Decision

One mechanism, in `alignment/initial_placement.rs`: a **boundary-triggered
robust rescue pass** inside the focal sweep. Engaged ONLY when the sweep
optimum is pinned at the search boundary AND its error is pathological
(> 10 px) — healthy solves never enter the pass, so their results are
bit-identical to before. Per-observation residuals of the boundary solution
(`ba::observation_residuals_v1`) identify the offending observations
(> 20x the median residual); they are dropped and the sweep re-run on the
cleaned set. The per-candidate sweep diagnostics log at debug level.

### Consequences / validation

- AKAZE `real-boat-fullres`: 46.381 px → 2.244 px — the recorded AKAZE
  2.24 px signature and the committed baseline's framing (3370x823) are
  RESTORED (the failure had been rendering 3439x840); the baseline file is
  refreshed with the rescue-path render (SSIM-verified).
- ORB behavior is byte-identical end to end (all four gates at their
  recorded signatures, no baseline change): 0.815 / 2.525 / 5.752 / 1.769 px.
- A dataset the rescue cannot save still fails the gate honestly.
- Known limitation: with the majority of observations false, the
  median-based robustness assumption breaks (majority-vote); the trigger's
  conservatism keeps this out of proven paths.
- Update 2026-10-07 (pipeline-side completion): the render pipeline's own
  rotation-panorama focal sweep could still pin at the boundary when it
  re-solved from control points containing the same false pairs — the
  rescue lived only in the alignment stage, and the real-boat-fullres
  AKAZE baseline had captured that boundary-geometry render (its framing
  was correct, its geometry was the boundary compromise, not the
  alignment's rescued geometry). `compute_bundle_adjust`'s sweep now runs
  the same boundary-triggered rescue at track granularity (scored against
  a non-degenerate hint-focal reference solve, because the boundary
  solution's own residuals are globally inflated and cannot feed a
  median-relative test; drop at 20x the median track error) and the
  rescued pipeline render is byte-identical to the alignment stage's
  rescued render; the affected baseline was regenerated deliberately
  (cold cache — the warm-cache gotcha masked the first attempt).

---

## ADR-0010 — Joint lens+pose optimization: a strictly adoption-gated LM polish; the robust-vs-mean trade-off keeps it a recorded negative on current fixtures

Date: 2026-10-03 (solver hardening for real captures).

### Context

The backlog's "joint lens+pose" note documented two failed greedy refit
variants for distortion-scene self-calibration (V1 pinhole pair-Kabsch refit
→ garbage fits under strong distortion; world-position refit → focal/radial
gauge coupling) and named the sanctioned directions: Levenberg-Marquardt
over (focal, k1..k3, rotations) with regularization, or candidate scoring at
converged pose fits with gauge-fixing. The V2 coordinate-descent alternation
(`optimize_lens_groups_v2`) scores lens candidates against stale rotations
outside the pure-focal scene — precisely the documented mixed-focal
divergence mechanism — so distortion self-calib (`focal+dist`/`full`) had no
gauge-safe path.

### Decision

Implemented the LM direction: `panobella-core/src/ba_lm.rs`
(`joint_lm_polish`), invoked at the end of `solve_observations_tracks_v2`
only when `self_calib ∈ {focal+dist, full}` AND the scene is not pure-focal
(pure-focal keeps its exact closed-form path untouched). Formulation:

- Parameters: tangent-space rotation increments (R' = exp([ω]×)·R, folded
  into the base rotation on acceptance) for every non-root, non-fixed image;
  a RELATIVE focal scale per lens group (clamped to the LensClamps band);
  absolute k1/k2/k3 per group where unlocked. Principal point stays locked
  (the default); rolling shutter stays out (the RS grid remains its
  estimator).
- Residuals: the same per-pair bearings→world-dir→radtan projection
  `objective_tracks_v2` uses, with the same Huber(3px) robust loss and the
  same z-score regularization rows against the ORIGINAL obs lens baseline —
  the gauge anchor. Invalid-geometry pairs contribute the real objective's
  exact sentinel cost but NO residual row (never a gradient pull; during
  development a 1e6-constant sentinel instead of the real cost_px2(1e6)
  formula made the LM walk the focal to its lower clamp — the sentinel cost
  must match the objective exactly).
- Descent: Levenberg-Marquardt with numeric central-difference Jacobians
  (the parameter count is tiny), damping on the J^T J diagonal, deterministic
  by construction (fixed parameter order, sequential evaluation).
- ADOPTION GATE (the load-bearing safety): the polish result replaces the
  alternation's state only when the real `objective_tracks_v2` AND the plain
  mean reprojection error both improve. `PANOBELLA_DISABLE_LM_POLISH=1`
  disables the pass for A/B measurement.

### Results (honest, both fixtures)

- `synthetic_wide_calibration_recovers_close_params` (mild distortion): the
  LM reliably lowers the real objective (e.g. 1826.8 → 1281.7 Huber cost
  units from the alternation's converged state) — but every accepted step
  trades plain-mean quality for robust-cost quality: the Huber saturation
  lets bulk-residual gains buy outlier growth. The adoption gate rejects
  100% of these walks; final output is byte-identical to the alternation's
  (verified). The fixture keeps passing at its recorded values.
- `synthetic_strong_distortion_calibration_converges` (k1=-0.55): same
  outcome, dominated by invalid-pair sentinels (~18% of pairs are
  behind-camera at the converged state). Gate rejects; output byte-identical.
- Real-photo gates (boat/prague/newspaper @10px, boat-fullres @5px), BOTH
  detector builds: unchanged at their recorded signatures (0.815 / 1.769 /
  2.525 / 5.752 px ORB; 0.942 / 2.244 / 1.852 / 4.448 px AKAZE) — the pass
  is inert outside distortion self-calib.

### Conclusion and follow-up

The negative result extends to the LM direction AS FORMULATED: descending
the robust objective jointly cannot be trusted to improve the repo's
calibration-quality metric (plain mean), and the gate — not the optimizer —
is what preserves correctness. The machinery ships behind the strict gate
(harmless where it never adopts, load-bearing the day a formulation passes
it) with three documented next directions: (a) a plain-LS joint LM (no
Huber) from the Kabsch-seeded start, accepting the gauge-coupling risk the
backlog describes and countering it only with the regularization rows;
(b) candidate scoring at converged pose fits with per-candidate gauge fixing
for the alternation's score closure; (c) two-phase robust-then-mean descent.
The proxy-cost lesson is recorded for all of them: the optimizer's internal
cost, the descent target, and the adoption metric must be the SAME function,
or the difference becomes the failure mode.


## ADR-0011 — Solver world frame is y-up: the engine-wide vertical-flip root cause, fixed at the pixel/bearing boundary (2026-10-08)

**Context.** A side-by-side comparison with PTGui (3 real sets stitched through both UIs) found every Panobella panorama — app Create, `export`, and
the canonical `stitch` path — vertically mirrored (sky at the bottom, content
v-flipped), while all internal metrics looked healthy and every dataset gate
was green. The stored baselines carried the same flip (dark water band on
top, bright sky at the bottom in `real-boat{,-fullres}/panorama*.png`), so
SSIM could not see it; the mirror-calm boat scene made the flipped output
read as a plausible reflection.

**Root cause.** The BA solver's world frame inherited the root camera's
pixel convention (y down, inherited through the pinhole unprojection
`y = (py − cy)/f`), while the panorama render canvas is y-up (row 0 is
+90° latitude). The two frames differ by a y-reflection, so solved rotations
(R in the y-down frame) rendered as `F·R·F` of the physical rotation — a
vertical mirror. Every internal metric (control-point reprojection) is
frame-consistent and therefore blind to it; gyro/EXIF pose priors
(`rotation_matrix_from_yaw_pitch_roll_deg`, y-up) were inconsistent with the
solver frame on top of it.

**Decision.** One world frame everywhere: **solver world = render world =
right-handed, +y up**. The camera-y negation lives at exactly the
pixel↔bearing boundary, wrapping the standard-CV (y-down) lens model so
distortion coefficients keep their native frame:

- `ba::bearing_from_pixel_yup` / `bearing_to_pixel_yup` (+ pinhole variants)
  — all solver bearing/projection sites go through them;
- `render::warp::project_world_dir_to_pixel` / `render::warp::bearing_from_pixel`
  — the render-side sampling boundary;
- the GPU kernel (`warp_sample.wgsl`) and the PE TypeScript renderer
  (`workbench/renderer/math/lens.ts`) carry the identical negation so all three
  implementations stay in parity.

Staleness is enforced, not assumed: BA cache keys carry a
`BA_SOLVER_FRAME` salt, stored `camera_solution` bumps to **version 2**
(v1 solutions are rejected as stale by the reuse gate, the seed gate, and
the session stale-flag), forcing a clean re-solve of every pre-fix project.

**Regression guards.** `ba::tests::solved_rotations_match_physical_yup_world`
(solve a synthetic y-up fixture, assert the solved rotation equals the
physical rotation, not its reflection) and
`render::warp::tests::world_up_samples_source_top_for_identity_camera`
(world-up must sample the source top half). Fixtures that baked in the old
convention were updated to generate pixels through the y-up convention
(straightening, viewpoint correction, preview thumbnail gradient).

**Consequences.** All rendered output changes orientation; dataset baselines
were regenerated cold in the same commit. Real alpha (transparent outside
coverage) shipped with the same regeneration since every buffer changed
anyway. A repeat of the comparison on the same photos confirms that the orientation now matches.

## ADR-0012 — High-DR tonal handling: auto exposure-fusion, coverage-fit framing, and the measured anatomy of the "dark render" gap (2026-10-09)

**Context.** The second comparison with PTGui (brava/malaga1/slovenia, real
handheld phone-RAW sets, 16-bit TIF sources) reported Panobella renders
"running dark with a crushed-shadow tail": per-source exposure p5 down to
−5.8 stops vs PTGui's +0.07…+0.11, and 16–31% of auto-framed canvases fully
transparent. Exposure-fusion blending fixed most of it but was opt-in.

**Investigation (what it was NOT).** The 16-bit input path is tone-correct:
16-bit sRGB TIFs decode sRGB→linear *before* interpolation
(`sample.rs`, `AssumeSRGB`), the blend runs in linear light, and the encode
applies the same transfer in reverse (`color/transfer.rs` has roundtrip
tests). The exposure-comp solver is relative-only (anchor gain 1, clamped
[0.5,2]×) and cannot darken a set against itself. The reported per-source
exposure metric itself was inflating the gap: it warped the panorama back
onto each source frame using the rectangle footprint, not the alpha channel,
so the new coverage-alpha transparent margins (ADR-0011) read as black
pixels. Re-measuring brava alpha-aware moves p5 from −3.7/−2.2/−5.0 stops to
−1.14/−0.93/−1.21 — most of the "crushed tail" was the transparent margin
artifact, which is a *framing* problem, not a tonal one.

**Decision 1 — framing fits the content, not the corners** (the bigger half
of the gap). `compute_optimal_output` previously inflated the footprint
bounding box by a fixed 4% margin per side. Rolled handheld frames push
single footprint corners to extreme lon/lat, so the rectangle grew bands no
source ever covers (brava: 22.3% of the canvas fully transparent; PTGui
keeps 2.9–12.3% wedges on the same material). The window is now fitted
against a footprint-coverage raster (0.5%-padded, boundary rows/columns
whose coverage is a sliver of the busiest row/column are trimmed, with a
0.5% total content-loss budget). The 6-camera-row framing test asserts
<10% empty and <3% content lost; brava re-rendered 22.3% → 11.7% empty
(canvas 5940×3321 → 5555×3128).

**Decision 2 — exposure fusion auto-enables on high-DR inputs.** The
remaining genuine shadow tail lives where multiband averaging pulls dark
tiles toward the mean of unequal exposures; Mertens-score fusion arbitrates
toward well-exposed sources instead. Measured on slovenia at the new framing
(alpha-aware, per-source exposure p5 / median in stops): default blend
−0.51…−2.28 / −0.97…+0.47; with fusion −0.19…−1.58 / −0.54…+0.85 (worst
frame 0535: −2.28 → −1.58; covered-canvas mean luma 61.6 → 73.8). PTGui sits
at −1.47…+0.42 / +0.12…+1.25 on the same sources.
`photometric.exposure_fusion_auto` (project schema, default true) turns the
fusion on when the decoded inputs measure high-DR — display-luma deep-shadow
mass (mean < 0.04-luma fraction > 5%) OR highlight span (median
log2(p99.5/p50) > 1.8 stops), thresholds calibrated on the comparison sets
(slovenia trips at 0.087/2.15; brava 0.002/1.41 and malaga 0.001/0.94 do
not). An explicit `exposure_fusion = true` still wins; setting
`exposure_fusion_auto = false` pins the pre-ADR-0012 behavior. The detector
is a pure deterministic function of decoded pixels (fixed decimation grid,
exact percentiles); brava re-rendered byte-identical with the knob live.

**Decision 3 — the 20-minute render was a per-sample fallback, not
inherent cost.** Profiling slovenia under `sample` showed the wall clock
dominated by `photometric::exposure::sample_linear_rgb`'s catch-all arm,
which converts the WHOLE decoded image per sample; 16-bit TIFF sources
(Rgb16/Rgba16) had no dedicated arm, so a 12 MP conversion ran millions of
times across the exposure-solve sampling. Rgb16/Rgba16 arms were added
(decode-before-interpolate via the shared policy, verified against
`sample::SampleImage`); the exposure stage collapses to noise. The old
fallback additionally quantized 16-bit inputs through 8 bits, so exposure
gains on 16-bit sets shift by well under 0.1% (baselines regenerated).
The rest of the pipeline (multiband render at 28 MP, PNG encode) is
inherent cost on this hardware; no pipeline restructure was made.

**Consequences.** Render defaults change on high-DR sets and on auto-framed
outputs: dataset baselines were regenerated cold in the same commit (any
baseline diff from the detector itself is called out in the commit message).
The DNG path gained the missing camera→sRGB linear conversion
(`raw.rs`, LibRaw-equivalent up to the render-side gamma) and RAW-aware
dimension reads; the app writes the ADR-0004 align framing on align
completion like the CLI. The focal sweep gained a heuristic-focal guard
(sparse 2-frame `accurate` regression: sweep 17.15px vs heuristic 3.03px —
the swept result is now only kept when it beats the direct heuristic solve).
Framing numbers: brava 22.26% → 11.74% fully-transparent canvas (5940×3321 →
5555×3128; emptiness inside the tight bbox 13.7% → 2.0%); slovenia
30.6% → 19.0% (the double-pass hourglass union leaves diagonal wedges no
axis-aligned rectangle can fill; PTGui's 12.3% comes from cutting real
corner content — the trim here is bounded to 0.5% covered-cell loss). The
malaga "fully-black bottom rows" (bonus finding) were 153 fully
*transparent* rows read as black by the alpha-dropping comparison script —
no projection off-by-one existed; the new framing leaves zero
fully-transparent rows there (4.4% total wedge emptiness).
Remaining, deliberately open: the slovenia tonal distance to PTGui is
dominated by their RAW development (DNG +1.1 stops, 2–5× sharper than the
LibRaw-developed inputs — a RAW-pipeline difference, not a stitcher one),
and multiband pyramid edge-leak near footprint boundaries contributes a
residual ~1-stop tail on ~1% of content pixels (fusion shrinks it; a
boundary-aware band pass is future work).

## ADR-0013 — RAW ingest: opt-in preprocess levels, DNG OpcodeList2 lens profiles, AsShotNeutral on developed files (2026-10-11)

**Context.** The feature comparison ("Pro-only + 13.x features
comparison") found our RAW preprocessing was fixed-strength
(3×3-median NR, two hard-coded radial CA scales) with no highlight
recovery, and the embedded-lens-profile path was a documented stub
(`raw.rs`) while PTGui 13.0 reads lens corrections embedded in
DNGs (DJI drones).

**Decision.** All new behavior is opt-in with legacy-default byte identity:
- `RawPreprocessParams` gains `noise_reduction_strength`
  (Legacy/Off/Low/Medium/High — new levels use a deterministic 3×3
  bilateral), `ca_mode` (LegacyFixed/Adaptive/Manual + manual scales;
  Adaptive reuses the `color::ca` estimator over an sRGB-preview encoding
  of the linear frame), and `highlight_recovery` (ratio method on the
  normalized CFA mosaic pre-demosaic, hard floor at clip). `Legacy`
  delegates to the historical bools; serde defaults keep existing project
  JSON meaning what it meant (pinned byte-identical).
- New `dng_opcodes.rs`: bounds-checked classic-TIFF IFD walker collecting
  OpcodeList1/2, opcode-record framing parser, WarpRectilinear
  destination→source polynomial mapping (per DNG SDK
  `dng_lens_correction.cpp`) into the forward src→dst
  `EmbeddedLensProfile` contract via closed-form series reversion
  (round-trip tested). Uniform K0 scale gated to |K0−1| ≤ 0.05; tangential
  or off-center payloads rejected conservatively; WarpFisheye parses but
  is not mapped (angle-domain model inexpressible in the rectilinear
  contract — recorded gap).
  *Superseded by ADR-0044:* the payload parser expected a byte count real
  files do not carry, and OpcodeList3 was not read; warps now apply exactly.
- `ExifSummary.white_balance_as_shot_neutral` surfaces DNG AsShotNeutral
  from developed TIFF/JPEG files (no Kelvin conversion — needs the camera
  matrix only the RAW decode path has).
- Extension findings: rawloader dispatches on the TIFF Make tag;
  .MOS/.ERF/.MEF/.KDC decode (already listed), .FFF routes but has no
  decoder, .STI is absent — pinned by `raw_extension_list_keeps_rawloader_dispatch_formats`.

## ADR-0014 — Output set: tone-mapper operators, ACES output presets, 8-bit dithering — default-off with byte-identity gates (2026-10-11)

**Context.** PTGui offers a tone mapper with operator behavior, ACEScg/
ACES2065-1 output presets (12.8), and dithers 8-bit output (12.0); ours had
one fixed tone pipeline, six matrix profiles, and no dither code anywhere.

**Decision.** One theme: every addition is additive and gated by byte
identity against the legacy path.
- `ToneMapOperator { Classic (default), ExtendedReinhard, FilmicHable }` +
  `white_point` in `ToneMapParams`. Classic is bit-identical to the legacy
  pipeline (test-pinned against a verbatim copy across 258 inputs incl.
  infinities). Hable chosen over an "ACES fit" (multiple divergent fits
  exist; Hable's constants are a single published set); ExtendedReinhard
  per-channel `x(1+x/w²)/(1+x)` approaches Classic as w→∞.
  CLI: `--tonemap-operator`, `--tm-white-point` on `stitch`.
- `OutputPrimaries::AcesCg` (AP1) / `Aces2065_1` (AP0), ids
  `aces_cg`/`aces2065_1` — scene-linear, HDR-appropriate, mirroring
  `linear_rec2020` in the auto policy. Primaries/white verified against
  Academy S-2014-004 / S-2013-001 (test-pinned to published matrices at
  1e-6); ICC via generalized Bradford ACES-white→D50; EXR chromaticities
  round-trip incl. AP0's negative-y blue. The sRGB-TRC pairings exist in
  the id mapping but are never advertised.
- `DitherMode { Off, OrderedBayer8, FloydSteinberg }` (serde
  `off|ordered|floyd-steinberg`) at the f32/u16→u8 quantization boundary
  only: quality-render RGBA8 tile loop (Bayer phase keyed on full-output
  coordinates, FS state resets per tile), engine u16→u8 assembly
  (historical `/257` scale so Off is bit-identical), CLI
  `--dither` on export+stitch, project `output.dither` (omitted from JSON
  when Off), desktop `format_options.dither`. FS is serpentine; dithering
  operates on output-encoded values (no extra color transform); 16/32f
  outputs are never dithered. Previews/patches/layer exports stay Off.
  Byte-identity gates: two equivalence unit tests plus an e2e CLI test
  (`dither_export_cli_tests`).

## ADR-0015 — Batch: fixed-count grouping, format honoring, align-only (2026-10-11)

**Context.** PTGui's Batch Builder offers a "fixed number of images" detect
mode, the batch stitcher honors per-job output formats, and `-createproject`
writes solved projects without rendering. The desktop lacked PTGui 13.0/13.3
smalls (non-adjacent CP cleanup UI, color sampler, detail-viewer snapshot,
200-pair assistant cap).

**Decision.**
- Fixed-count grouping groups every N images in stable rel-path order
  (capture times ignored for membership); the remainder is kept
  iff `>= min_images` else reported `remainder_too_small` (distinct from
  `group_too_small`); missing `fixed_count_size` is an error, never a
  silent fallback. Additive to the three existing modes (byte-identical).
- `BatchJob.format` is now honored by the standalone runner via
  `batch::output::BatchOutputFormat` (png default = legacy bytes; jpg
  quality; tiff8/tiff16 with exact `v*257` 8→16 scaling); unknown values
  error. `--align-only` reuses `compute_alignment_artifacts` +
  `build_camera_solution` (no new pipeline surface) and writes
  `<stem>.aligned.project.json` into the job's output dir — input projects
  stay untouched so runs are re-runnable.
- The 200 missing-pairs cap has one semantic owner (project schema default)
  mirrored in core, desktop fallback, and browser-mock so all surfaces
  agree. Desktop file-writing commands (snapshot) live in `POLICIES` as
  FilesystemExport/requires_user_path, never safe-no-policy — the scanner
  tests enforce call-site/policy symmetry.

## ADR-0016 — Output formats and metadata: 16-bit PNG, JXL decode, DNG writer options, XMP on every format (2026-10-11)

**Context.** PTGui 13.0/13.4 output-format surface (JXL, JP2, 16-bit PNG,
compressed DNG with UniqueCameraModel, half-float HDR DNG) and its
metadata-on-every-output behavior vs. ours: PNG 8-bit only, no JXL anywhere,
uncompressed Linear DNG, XMP embedded in JPEG only.

**Decision.**
- **XMP embedding gate is one rule everywhere**: embed iff (project metadata
  non-default after the use_source_gps/use_source_orientation flags) OR
  (photosphere: spherical && 2:1). Writers take `Option<&str>` and are
  byte-identical when `None`. TIFF/DNG: tag 700; PNG: `XML:com.adobe.xmp`
  iTXt; EXR: `xmp` header text attribute. Engine TIFF16 assembly uses the
  same gate.
- **png16 encode policy**: LDR 8-bit render promoted with the same `v*257`
  scaling as tiff16; the desktop Create flow renders native rgb16 verbatim.
  16-bit outputs are never dithered (ADR-0014).
- **DNG UniqueCameraModel** = first RAW input's normalized `"<make> <model>"`,
  else the fixed default `"Panobella Linear DNG"` (byte-identical default;
  ColorMatrix1 always present so color apps never see an unresolvable key).
- **Partial-pano GPano** (no output-FOV data available): 2:1 canvas = full
  pano unchanged; aspect ≥2:1 → horizontally-full (FullPano=(w, ⌈w/2⌉), crop
  centered vertically); otherwise vertically-full (FullPano=(2h, h)) — both
  satisfy the `cropped+offsets ≤ full` invariant the old `full==cropped`
  values violated. `GPano:InitialViewHeadingDegrees="180"` written when a
  heading is set (12.10 correction).
- **Deliberately deferred**: JP2 encode (the `jpeg2k` crate has no public
  pixel constructor), JXL encode (libjxl is a C++ CI dependency, and the
  `tiff` crate exposes no custom-compression hook for TIFF/DNG JXL), and the
  f16 BaselineExposure workaround (our f16 clamp is tested). JXL decode uses
  `jxl-oxide` (pure Rust): full resolution, first frame, orientation
  applied, bit-depth-preserving.

## ADR-0017 — Metadata-seeded placement + auto-level: EXIF compass ingest, one shared world rotation, solution-level provenance (2026-10-11)

**Context.** PTGui seeds poses from EXIF compass/GPS image direction and DJI
gimbal data, flags such projects "roughly positioned", and auto-levels from
orientation sensors. Most of the machinery already existed (XMP
gimbal/GPano/Apple pose parsing, `MetadataPlacementPrior` seeding in both
solve engines, guided pair search, `project.metadata_placement`); the gaps
were EXIF-native compass reading, auto-level, provenance, and an opt-out.

**Decision.**
- `ExifSummary` surfaces EXIF GPS IFD `GPSImgDirection`(+Ref) as a yaw-only
  Compass prior (confidence 0.55; declared "M"/"T" ref recorded verbatim, no
  declination applied; wrap180 normalization). `merge_metadata_summaries`
  prefers the higher-confidence capture-pose summary so a yaw-only EXIF
  compass cannot mask a full gimbal yaw/pitch/roll XMP pose.
- **Auto-level is a single shared world rotation**: mean of prior-derived
  camera-ups (`R_i·e_y`) → Rodrigues rotation L with `R_i' = L·R_i`,
  `t_i' = L·t_i` applied post-solve — relative geometry (and the solver's
  reprojection metric) is invariant. Activation gates, all deterministic:
  flag on, complete pitch/roll prior coverage, per-image up within 45° of
  mean, mean-up vertical component ≥ 0.05 (near-nadir sets untouched), tilt
  ≥ 0.05°. Applied in both solve engines after prior restoration; skipped
  for honored stored solutions and keep-existing prefixes (already leveled —
  re-applying would double-rotate).
- **Provenance lives on the solution** (ADR-0006-consistent): leveled poses
  ARE `camera_solution.poses`; `camera_solution.placement` (serde-defaulted,
  omitted when absent) records `auto_level_applied` +
  `auto_level_mean_tilt_before_deg`; per-image which-fields stays in
  `project.metadata_placement.images[].prior.tags_used`.
- `--no-auto-level` on align/stitch flips
  `metadata_placement.auto_level`, which feeds `camera_solution_inputs_hash`
  — toggling correctly invalidates stored solutions. Note: adding the
  settings field changed the hash for all projects once (one-time clean
  re-solve).
- Deferred: Apple CMTime motion track (inaccessible via kamadak without a
  new dependency; the XMP `apple-fi:Pose*` namespace was already parsed),
  magnetic declination (declared ref used as-is), desktop UI toggle
  (inherits the on-by-default project setting).

**Addendum (2026-12-26): auto-level measures up in the solved world.** The
solver holds the first image at the identity, so averaging the priors'
camera-ups (`R_prior·y`) and turning the solved world by it doubled the tilt.
Each image now contributes `R_solved·R_priorᵀ·y`, which does not depend on yaw;
the images must agree within 45 degrees, and their mean is made vertical. Sets
whose cameras have no level horizon in view are still skipped. Priors of weakly
matched images are restored after the leveling. DJI gimbal and GPano pitch and
roll have the opposite sign to ours and are converted where a prior becomes a
rotation. `auto_level_mean_tilt_before_deg` is now the tilt of the solved world.
Proven on synthetic captures only: no local photo carries tilt data.

## ADR-0018 — Factory camera/lens database: user-first merge with provenance, factory entries only ever add matches (2026-10-11)

**Context.** The auto-match machinery (`lens_db.rs`, `camera_db.rs`) shipped
empty; PTGui carries named fisheye/360-rig profiles recognized from EXIF and
updated per release. Note: core has no lens-DB references — the shared
implementation lives in `panobella-project` (invoked from CLI/Tauri
commands), which is where the merge is wired.

**Decision.**
- Factory data ships as embedded deterministic JSON
  (`factory_db/{lenses,cameras}.json`, `include_str!`), every entry with a
  `source` provenance string (manufacturer spec sheets / public optical
  facts), unknown values explicitly null.
  Seed: 8 fisheye lens entries (9 focal variants), 6 one-shot-360 camera
  entries matching `Oneshot360Config` families.
- **Merge semantics: `merged = factory \ overridden ∪ user`.** A factory
  entry is dropped when a user entry matches its `stable_id` OR any of its
  identity strings (exact-after-normalization) — conservative, so factory
  entries can only add matches where the user DB covers nothing; existing
  user DBs behave exactly as today (no new ambiguity). `provenance:
  Some("factory")` distinguishes rows in CLI lists and the desktop dialogs
  (factory rows are not deletable).
- `camera_model_any` factory lens entries match on lens identity alone
  (camera_score 0); a camera-specific user entry always outranks them.
- Factory parameters are **derived, not invented**: intrinsics from focal
  length / nominal sensor mm at image size via the existing
  `apply_variant_to_lens_group`, distortion 0, all locks open — overridable
  defaults feeding the solver, never locked values.
- Maintenance: add entries to the JSON files; validation tests schema-check
  every entry against the DB entry types and pin identity-key uniqueness +
  user-override behavior. Lens *types* (circular/diagonal fisheye) and image
  circles are carried as sourced facts in the JSON but not yet applied to
  rendering (`LensModelKind` is pinhole-radtan only) — future-schema-ready.

## ADR-0019 — Insta360 .insp ingest: content-sniffed JPEG with geometry-first variant detection and a provenance-carrying quirk table (2026-10-11)

**Context.** PTGui 13.0 reads `.insp` directly ("they're JPEGs with a
different extension"); 13.3 centers Insta360 X3/X4/X5 second fisheyes on
import; 13.10 works around DJI Pocket 3's metadata-induced 180° rotation.
We rejected `.insp` at the extension level.

**Decision.**
- `.insp` is treated as a JPEG by content everywhere (dimensions, EXIF,
  raster decode). Variant classification is **geometry-first with metadata
  override**: GPano XMP ⇒ stitched equirect (ingest as a normal image;
  vendor docs state un-stitched .insp carries no XMP, so GPano presence is
  conclusive); else 2:1±5% ⇒ side-by-side dual-fisheye, 1:2±5% ⇒ stacked,
  photo ratios ⇒ single-eye pass-through; anything else gets an actionable
  "unsupported .insp layout" error naming dimensions/rig/known layouts.
  Known limitation: a 2:1 stitched file
  without GPano renamed `.insp` classifies as dual-fisheye — in-camera
  stitched output is conventionally `.jpg`.
- **Quirk table** (`alignment/oneshot_quirks.rs`): static
  `OneShotRigQuirks` entries keyed by make-gated lowercase model-contains
  (first match wins), each with a provenance string; unknown rig ⇒ no
  quirk. Seeded from the public PTGui release notes: Insta360 X3/X4/X5
  (second eye centered) and DJI Osmo Pocket 3 (180° rotation fix).
  Quirks fold into `DualFisheyeParams` (yaw placement, new serde-defaulted
  `rotate_180`) in one function shared by CLI and desktop; file-derived
  layout overrides preset crops.
- The dual-fisheye loader reads by content sniff, and `run_align`'s
  `--dual-fisheye` branch routes per file (split vs pass-through vs error)
  with sequential output ids preserving front=2i/back=2i+1 numbering.
- Deferred: stacked-layout rigs (no confidently sourced entry yet — the
  code path is tested), ONE X/X2/X6/QooCam/GoPro `.360` quirks, real vendor
  fixtures (licensing; synthetic JPEGs cover the formats).

## ADR-0020 — Output encoders: JP2 always-on (vendored OpenJPEG), JXL behind `jxl-encode` (system libjxl), f16 DNG BaselineExposure auto policy (2026-10-11)

**Context.** Three PTGui 13.0/13.4 output leftovers: JP2 encode (blocked on
`jpeg2k`'s pub(crate) constructors), JXL encode (no pure-Rust encoder
exists), and the 13.4 f16-HDR-DNG BaselineExposure workaround.

**Decision.**
- **JP2 encode** uses `openjpeg-sys` at the identical version already
  vendored+compiled for decode (zero new C sources): lossless reversible
  5/3, rate 0, single layer/tile, LRCP, 64×64 code-blocks, no MCT, zero
  worker threads — deterministic per lib version. Policy constant
  `JPEG2000_ENCODE_POLICY`; round-trips through the production decoder.
  XMP is not embedded (no encode-side metadata-box API).
- **JXL encode** ships behind the optional `jxl-encode` cargo feature
  (never default; cli/tauri passthrough wired): system libjxl via
  `jpegxl-rs`/`jpegxl-sys` (verified against Homebrew jpeg-xl 0.12 on
  macOS arm64). Policy: lossless, effort 7, `uses_original_profile=true`
  (no XYB), no parallel runner → run-to-run byte identity per libjxl
  version (same stance as OpenJPEG). Color via structured
  `JxlColorEncoding` (srgb for engine/desktop tile paths; primaries+
  encoding threaded on the CLI); optional XMP switches to container form.
  Feature-off entry points return the actionable "rebuild with
  --features jxl-encode … brew install jpeg-xl" error. TIFF/DNG JXL
  compression remains unavailable (the `tiff` crate exposes no
  custom-compression hook).
- **f16 HDR DNG BaselineExposure** (a workaround for readers that clamp): auto policy `k = ceil(log2(max f16-clamped sample))`
  capped at 16; `k=0` (in-range data) keeps output byte-identical and
  writes no tag; `Some(0)`/`Some(k)` force off/fixed via
  `TiffOptions.dng_f16_baseline_exposure_shift`. Samples scale by 2^-k,
  tag 50731 (+k EV) written only when k>0; readers cancel via stored ×2^k.
  Float32 DNG and plain TIFF are never shifted. Verified: no dataset or
  baseline uses f16 DNG, so the deliberate byte change cannot move a gate.

## ADR-0021 — Apple orientation ingest: AccelerationVector gravity prior with honest channel audit (2026-10-11)

**Context.** PTGui 13.0 reads iPhone accelerometer/compass data for initial
placement. Channel audit, all verified from primary sources (ExifTool
Apple.pm/MakerNotes.pm, metadata-extractor, MediaInfo):
- kamadak-exif 0.5.5 does NOT decode vendor maker notes (`Tag::MakerNote`
  is raw `Value::Undefined`), so a hand-rolled Apple IFD mini-parser is the
  only no-new-deps path (container: "Apple iOS\0", IFD at blob offset +14,
  value offsets blob-relative, byte order inherited).
- The brief's "CameraOrientation 0x000B" premise was WRONG — 0x000B is
  `BurstUUID`; the usable tag is 0x0008 `AccelerationVector` (rational64s×3,
  g; +X=left side, +Y=bottom, +Z out of the rear camera). "ImageCaptureType
  6 = Panorama" is community folklore — used only as a display-axis hint,
  raw value recorded verbatim.
- XMP `apple-fi:Pose*Degrees` was already parsed. The QuickTime
  CMTime motion trailer stays deferred (no public spec).

**Decision.** `AccelerationVector` decodes to a gravity prior
(`CapturePoseSummary`, kind PhoneImu): pitch = asin(−a_z)
(orientation-independent), roll = atan2 against the stored EXIF
orientation's display axes (mirrored orientations skipped with an issue
rather than a wrong roll); yaw is unobservable from gravity. Confidence
0.75 (above the 0.45 placement gate, above yaw-only compass 0.55);
compass+accel combines to 0.85, tying XMP full poses with EXIF winning ties
(ADR-0017 rule). Priors flow into the existing
`MetadataPlacementPrior` seeding unchanged; auto-level activates from
Apple pitch/roll. Non-Apple images are byte-identical (header check
returns before any issue). `apple_read_pixel_dimensions` falls back to
Exif-IFD PixelX/YDimension — real iPhone JPEGs never write ImageWidth/
Length in IFD0 (EXIF forbids it in JPEG), so the pano strip-axis decision
needs the fallback.

## ADR-0022 — Input fisheye lens model: equidistant kind with circle semantics, default-off, model-aware staleness gates (2026-10-11)

**Context.** The input lens model was pinhole+radtan only; PTGui treats
circular and full-frame (diagonal) fisheyes as first-class input lens
types. The factory DB (ADR-0018) carried sourced lens-kind/FOV facts with
no consumer.

**Decision.**
- `LensParams { kind, fisheye }`: equidistant mapping
  `θ = √(xn²+yn²)`/`f_eq`, bearing `(sinθ/r·xn, sinθ/r·yn, cosθ)`;
  `f_eq = r_circle / θ_max` from published FOV spanning the circle
  diameter. Circle semantics: circular = inscribed circle (`min(w,h)/2`),
  full-frame = sensor diagonal (`hypot(w,h)/2`); coverage cull at
  `θ > fov/2` in BOTH boundary directions (the projection is defined past
  z=0 — the radtan behind-camera cull moved into the dispatcher so >180°
  lenses project legally).
- Distortion composes the SAME radtan polynomial on the ANGLE-domain
  radius (OpenCV `fisheye` style); k/p act on a different radius domain
  than in pinhole mode. A model switch resets k1..k3/p1..p2 to zero (fresh calibration basis); cx/cy survive.
- **Default-off pinning**: `kind`/`fisheye` serde-defaulted and omitted at
  default (byte-exact LensParams JSON pin + project-serialization pin);
  real-photo gates and baselines unchanged (real-boat-fullres 1.769px,
  real-boat 0.815px).
- **Model-aware staleness** (three gates, because lens groups feed the
  inputs hash but not the model a solve actually used): `align` skips
  persisting a pinhole-solved camera solution when lens groups are
  non-pinhole; the pipeline reuse gate rejects stored solutions whose
  lens model contradicts the project's; the desktop lens-type command
  marks the project dirty. Synthetic-fisheye fixture: ORB matchability +
  project-level solve <1.0px residual with the fisheye lens on all solved
  cameras.
- GPU quality render falls back to CPU for fisheye sources (kernel is
  pinhole-only); **known limitation**: the PE live view samples sources
  through a radtan-only TS/GLSL path (`interop.ts::intrinsicsFor`,
  `shaders.ts::distortRadtan`), so fisheye projects render inaccurately in
  the PE until the model is ported (engine
  previews, CLI renders, and final quality are model-aware).

## ADR-0023 — PE live-view fisheye parity: per-image model uniform, engine-mirrored cull order, append-only fixture strategy (2026-10-11)

**Context.** ADR-0022's known limitation: the PE sampled source images
through a radtan-only TS/GLSL path while the engine was model-aware.

**Decision.**
- **Shader dispatch is a per-image `int u_lens_model` + `float
  u_fov_theta_max`**, not a full circle-params set: in the render direction
  (bearing→pixel) the circle format only matters when deriving `f_eq` from
  the published FoV, and the backend already persists `fx/fy = f_eq` — the
  sample pass needs only the angle cull. One program; the legacy radtan
  branch is textually preserved (all 41 pre-existing gl-parity cases green
  with no ratchet exceptions — the rectilinear path is bit-stable).
- **Cull parity mirrors `warp.rs`, not the lens-level dispatcher**: the
  wrapper culls `z ≤ 1e-9` before the lens dispatch for every model (so
  >180° sources never sample past z=0 through the render path), then the
  fisheye branch adds the `θ > θ_max + 1e-9` image-circle cull, then the
  shared image-bounds cull — the same order as the engine, so
  outside-circle samples produce the identical transparent/excluded result.
- **TS dispatch shape**: `kind?: "PinholeRadtan" | "FisheyeEquidistant"`
  optional on the TS `LensParams` (missing = legacy, so the dispatch can
  never alter pre-fisheye behavior); `intrinsicsFor` degrades malformed
  fisheye payloads to the serde default (circular/180°). hit-test and
  overlays needed no changes — they route through `math/lens.ts`, where the
  dispatch lives.
- **Fixture strategy is append-only**: fisheye-INPUT cases (3 new:
  spherical/circular_fisheye/rectilinear output canvases × fisheye source
  lens) appended after the legacy + offset cases so generation stays
  order-stable and every pre-existing artifact is byte-identical (manifest
  insertions only, zero modified files). Golden math sets gained 3 engine-
  generated fisheye lens sets (incl. full-frame 210° past-z=0 pins) with
  the same append discipline. New cases meet the base §9 bars outright
  (ssim ≥ 0.998).
- GPU warp-kernel port remains open (performance-only; CPU fallback is
  correctness-safe) — needs its own GPU-vs-CPU fisheye golden gate under
  `--features gpu`.

## ADR-0024 — JP2 XMP box-splice and the "16" format-surface convention (2026-10-11)

**Context.** OpenJPEG's encoder exposes no metadata-box API; the desktop
Create flow lacked 16-bit JXL; the SDK/batch/engine stable surfaces didn't
enumerate the new formats.

**Decision.**
- **JP2 XMP is spliced, not encoded**: a standard `uuid` box (4-byte BE
  length + `uuid` + the shared 16-byte XMP UUID + packet 0-padded to
  16-byte alignment) is inserted into our own deterministic OpenJPEG output
  between `jp2h` and `jp2c` (box order asserted, existing XMP boxes dropped
  first → idempotent). The crate shares one XMP UUID definition between the
  read path (the test oracle) and the writer. JP2 joins the unified XMP
  gate (`build_xmp_for_output`: metadata-presence OR photosphere 2:1);
  no-metadata output stays byte-identical (pinned).
- **"16" suffix = native 16-bit pipeline route**: `png16`/`jxl16` render
  rgb16 verbatim (6 bytes/px in-memory cap accounting on the desktop Create
  flow), never dithered; the batch runner (rgba8-only) promotes with the
  same `v*257` scaling as tiff16. `CreateOutputFormat::Jxl16` mirrors
  Png16's routing exactly.
- **Stable surfaces enumerate the new formats**: SDK
  `v1::export::OutputFormat` (Png/Png16/Jpeg/Tiff16/Jxl/Jxl16/Jp2 —
  Jxl/Jxl16 gate to the actionable feature-off error at export time; the
  legacy `format: String` field is unchanged for API compat), batch
  `BatchOutputFormat` (+Png16/Jp2/Jxl/Jxl16, aliases `jpx|jp2|j2k`), engine
  + CLI `normalize_engine_output_format` (+png16/jxl16), project schema
  `output.format` validation extended.

## ADR-0025 — JXL-compressed TIFF/DNG: compression 52546 on a hand-rolled classic-TIFF writer, with the libjxl 16-bit container unwrap (2026-10-12)

**Context.** PTGui 13.4 writes JPEG XL-compressed TIFF and DNG ("enabling
much larger panoramas within DNG's 4 GB practical limit"); the `tiff` crate
exposes no custom-compression hook, blocking the existing
`TiffCompression::JpegXl` enum value.

**Decision.**
- **Spec facts** (researched, sources in the implementation): compression
  code 52546 is defined by DNG 1.7.1.0 (the only spec-registered
  TIFF-embedded JXL definition); libtiff ships the tag surface but no
  codec. Strips carry bare JXL codestreams (spec recommendation for
  multi-segment images; matches the Adobe DNG SDK). Parameter tags 52553
  `JXLDistance` (FLOAT, 0.0 = lossless) and 52554 `JXLEffort` (LONG, 7)
  describe the encode; `JXLDecodeSpeed` (52555) is omitted. DNG-JXL
  requires DNGVersion/BackwardVersion 1.7.0.0.
- **libjxl 0.12 finding (verified empirically + from source)**: 16-bit
  encodes ALWAYS come out in ISOBMFF container form — `bits > 12` clears
  `modular_16_bit_buffer_sufficient` → codestream level 10, which exists
  only inside the container. Since TIFF strips must hold bare codestreams,
  the strip encoders apply a deterministic unwrap (`jxlc` payload, or
  `jxlp` payloads minus their 4-byte indices) before embedding; jxl-oxide
  round-trip proves exactness. 8-bit encodes are bare as-is.
- **Writer structure**: a hand-rolled classic-TIFF writer in
  `formats/tiff_jxl.rs` (~1 MiB-uncompressed strips, libtiff-style),
  sharing the DNG tag surface with the crate-written DNGs via extracted
  helpers (`dng_description_string`, `dng_color_matrix1`,
  `encode_rgb_f16*` — pure extraction, byte-identical). Validation runs in
  BOTH builds before anything is written; feature-on dispatches, feature-off
  returns the existing actionable error. All six TIFF/DNG entry points
  route `TiffCompression::JpegXl` now.
- **BigTIFF is deliberately unsupported for JXL** (classic only; forced-On
  errors actionably): JXL's purpose is fitting under the classic 4 GiB
  ceiling, and the layout pre-checks total size so u32 offsets cannot wrap.
  RGBA16 (4 planes) rejected; Float32+JXL rejected (f16 is the HDR path);
  strips only (no tiles — DNG SDK parity).
- `--dng-f16-shift <auto|off|N>` completed the ADR-0020 CLI surface
  (Export + Stitch + legacy flatten; batch/headless stay auto — their
  engine runner produces no DNG).

## ADR-0026 — GPU fisheye warp port, and making the GPU parity gates non-vacuous (2026-10-12)

**Context.** ADR-0022/0023 left the GPU quality render falling back to CPU
for fisheye sources (`camera_lens_to_gpu -> None`), pending a GPU-vs-CPU
golden gate.

**Decision.**
- The equidistant model is ported to `warp_sample.wgsl` (per-image
  `lens_model: u32` + `fov_theta_max: f32` uniforms matching the Rust C
  layout): fisheye branch mirrors `project_bearing_to_pixel_fisheye`
  exactly (θ=acos → `θ > θ_max + 1e-9` circle cull → angle-domain radtan →
  scale/offset); the wrapper `z ≤ 1e-9` cull was aligned 1e-6→1e-9 to the
  CPU/PE contract (verified pixel-invisible: the band always projects out
  of bounds). `camera_lens_to_gpu` returns None only for non-finite/invalid
  intrinsics; `--gpu off` and non-gpu builds unchanged; CPU reference
  untouched (real-boat-fullres at its recorded 1.769px).
- **Three-layer parity contract**: kernel-level gates against an f64 CPU
  mirror evaluated at the kernel's effective hardware-bilinear position;
  render-time gates doing the same (`gpu_kernel_bilinear_pos`; tolerances
  unchanged 2e-3/5e-4); end-to-end byte gates ≤2 on non-wrapping gradients
  (the residual is the documented ≤½-texel sampling-convention offset).
- **Honesty finding, recorded**: the pre-existing render-level "GPU
  parity" tests were silently CPU-FALLBACK-VACUOUS — the render gate
  tripped on the half-texel convention and forced whole-render CPU
  fallback, so their green state never compared GPU pixels (pinhole truth:
  max diff 32 before fixing the test input patterns; now max 2 with GPU
  genuinely running, `fallback_reason=None`). The fisheye gates were born
  non-vacuous (180° footprint exposes the convention: 8.4e-3 raw → would
  trip at the old reference).
- Known follow-up: fixing the kernel uv convention itself
  (`uv=(sx+0.5)/dim`) would make GPU-vs-CPU byte-exact but changes pinhole
  GPU pixels; also noted for CI: `--features gpu` code sat invisible to
  default-feature gates (one compile break + 10 lints accumulated).

## ADR-0027 — GPU productization: center-sampling byte exactness, GPU-prefer as the shipped desktop default, one telemetry contract (2026-10-12)

**Context.** ADR-0026's follow-ups, after the GPU-vs-OpenCL
assessment: the kernel sampled with the endpoint convention
(`uv = sx/(w−1)`) while the CPU sampler interpolates at pixel centers; the
desktop app shipped GPU-prefer in settings while never compiling the GPU
stage; feature-gated code rotted invisibly.

**Decision.**
- **Kernel center-sampling is a blessed GPU-only output change**: the WGSL
  warp kernel feeds `uv = (sx+0.5)/dim`, matching the CPU sampler's texel
  centers; the output-direction grid (u = x/(max(w,2)−1)) was already
  matched and stays. Byte gates tighten to ±1 on sRGB-decode paths and
  **exactly 0 on rgb16/linear** — the ±1 is proven to be the adapter's
  hardware sRGB-texture-decode approximation (~2.5e-3 relative at dark
  values on Apple Metal), not sampling math (kernel parity ~2.5e-4 at a
  1e-3 bar). Render-time tolerances (2e-3/5e-4) stay as never-trip safety
  nets. A dedicated golden pins the new convention and an anti-vacuous
  case proves reverting the kernel fails loudly. CPU outputs are
  byte-identical everywhere (real-boat-fullres at its recorded 1.769px).
- **The shipped desktop default is GPU-prefer** — the honest default
  requires the feature edge: `src-tauri` previously pulled
  `panobella-pipeline` WITHOUT the `gpu` feature, so the warp stage was
  compiled out of the shipped app and any preference silently rendered
  CPU. The app now ships the GPU stage on, resolves the preference through
  one point (`resolved_gpu_runtime() -> (enabled, device_id)`) with the
  device id actually threaded (9 sites previously dropped it; `Specific`
  without an id resolves CPU rather than silently preferring), and proves
  the path in tests (`used=true backend=Metal device=Apple M1`;
  adapter-absent simulation records requested/used/fallback_reason).
  CPU remains the reference and the fallback; `Off` is the deterministic
  escape hatch; engine test fixtures stay `gpu: false` and CI pins CPU by
  construction.
- **One telemetry contract**: `QualityRenderDiagnostics.gpu_warp` →
  `run_report.gpu` (requested/supported/enabled/used/fallback_reason/
  selected_device) is the single source of truth; preview renders report
  through it too (they previously discarded their diagnostics); the desktop
  mirrors the last render into a read-only IPC surface that backs the new
  Preferences GPU section (adapter enumeration with honest no-adapter
  copy, device override, last-render diagnostics).
- **CI**: a `feature-gates` job in ci.yml (weekly cron + workflow_dispatch,
  macOS hosted runner — ubuntu ships libjxl 0.7 which cannot build
  `jxl-encode`) clippy-gates and tests the gpu/wgpu and jxl-encode
  surfaces; GPU execution tests self-skip without an adapter (contract in
  panobella-gpu/src/lib.rs), so build+lint always gate and execution gates
  where an adapter exists; real-GPU parity remains the self-hosted
  gpu-parity workflow. The gate immediately caught real in-flight rot —
  it works.

## ADR-0028 — 8-bit JXL TIFF and desktop Create XMP embedding: completing the format surface (2026-10-12)

**Context.** Two ADR-0025/0024 leftovers: 8-bit TIFF had no JXL route (the
`image`-crate writer ignores compression), and desktop Create wrote
metadata-free main outputs by design while PTGui embeds metadata during
create.

**Decision.**
- **8-bit JXL-compressed TIFF** follows the 16-bit pipeline with an RGB8
  3-plane contract (RGBA8 stays rejected, mirroring the RGBA16 precedent —
  one plane contract across bit depths; no rgba8 TIFF writer exists at any
  depth). 8-bit libjxl encodes are bare codestreams natively (bits ≤ 12 →
  level 5), so no container unwrap; the helper normalizes defensively.
  Non-JXL 8-bit TIFF intentionally ignores `opts.compression` (the legacy
  uncompressed writer is byte-identical, pinned).
- **Desktop Create embeds XMP under the engine's unified gate**
  (`build_xmp_for_output`, now public and reused verbatim —
  metadata-presence OR photosphere 2:1) in every main-output format with
  an XMP-capable writer (PNG iTXt, JPEG APP1, JXL box, JP2 uuid box,
  TIFF tag 700, EXR header attribute). This reverses the earlier
  metadata-free-Create choice in favor of PTGui's embed-during-create
  behavior; no-metadata output is byte-identical by construction and
  pinned. Desktop Batch keeps per-format defaults; the engine's 8-bit
  png/png16 arms remain non-embedding (noted follow-up).

## ADR-0029 — GPU kernel coverage: multiband blend on GPU, the per-pixel kernel library, and the measured CPU-side surprises (2026-10-13)

**Context.** The GPU path covered the warp only. This wave ports the blend
stage, lands a per-pixel kernel library, and records a measured assessment
of the hard kernels — which overturned three assumptions.

**Decision.**
- **GPU multiband blend (quality render, u8 path)**: per-work-tile pyramid
  kernels (gaussian downsample, bilinear upsample, 5-tap blur±, per-level
  blend) mirroring the CPU op-for-op; the CPU accumulates in f64 and stores
  levels as f32, WGSL has no f64, so the GPU accumulates in f32 with
  identical operand pairs and tap order. The stage is therefore **NOT
  byte-exact by design** (measured f32-accumulation residual ~1e-6 linear;
  end-to-end u8 bound ±1, pinned in `gpu_parity.rs` together with
  anti-vacuous telemetry asserts: `gpu_blend.used`, all tiles on GPU, no
  fallback, run-to-run byte-identical) — and the **16-bit/float render
  inners deliberately keep the byte-exact CPU blend**. Integration mirrors
  the warp stage: capacity pre-planned from the max work tile, raw weights
  uploaded once with the feather soften computed device-side in f32
  (`blend_tile_prepared`; the CPU precomputes only the fusion score planes),
  per-tile dispatch with
  disable-on-failure + per-tile CPU fallback counters, blend support
  independent of warp support (own device handle), telemetry under the
  ADR-0027 contract (`QualityRenderDiagnostics.gpu_blend`). Exposure-fusion
  score planes feed the GPU blender as extra weights (CPU-precomputed);
  out-of-core/disk-spill blending and the planar-mosaic path stay CPU
  (boundary noted).
- **Per-pixel kernel library** (`panobella-gpu/src/render_kernels/`,
  built as a tested library with wiring tickets; integration is the
  fast-follow): tonemap (full ToneMapOperator chain incl. ExposureOnly —
  measured ≤5e-7 vs f64 mirror), fill diffusion (Jacobi ping-pong, one
  dispatch per iteration, bitwise deterministic — measured ≤1.2e-7 across
  {1..200} iterations), ordered-Bayer dither (**byte-exact** vs the CPU
  quantizer, strict assert). Floyd–Steinberg and the u8 encode
  (view-transform + OETF + byte round) are **CPU-stays/non-goals**:
  serial error diffusion cannot hold the byte goldens under any parallel
  reordering, and byte-identical encode requires correctly-rounded
  `powf(1/2.4)` at quantization boundaries which GPU SFU math cannot
  guarantee — the encode ships only inside a future fused
  tonemap+encode+dither kernel. Every runner validates shape/dispatch
  limits host-side and returns Err → clean CPU fallback with
  `fallback_reason`.
- **Measured CPU-side surprises :**
  the opt-in `seam_mincut_band` graph-cut costs **97% of a render when
  enabled (324 s @24 MP)** because the graph is built over the whole-canvas
  bbox of the band and uses Edmonds-Karp — the fix is CPU algorithmic
  (per-component boxes + Boykov-Kolmogorov), not GPU; the seam-map
  transition ring-scan costs ~8–12% of every seam-on export and is
  removable byte-identically with a chamfer distance transform; the
  deghost module contains **no watershed** (median-deviation + box blur at
  1/8 res, +0.28 s). Hard-kernel verdicts: GPU max-flow NO-GO until the
  CPU rewrite lands; seam solver (greedy + ICM) DEFER (Gauss-Seidel →
  Jacobi cannot be byte-parity, only energy-parity — reopen if interactive
  seam editing lands); FS dither NO-GO (serial); exposure/vignetting/WB
  and mesh-fit NO-GO (too small). Full per-kernel table + ordered roadmap
  are not listed here.

**ADR-0029 addendum (2026-10-13) — the three pixel-stage kernels are wired
into the render path.** Fill (u8 site; rgb16/f32 stay CPU — the kernels are
near-exact but not byte-exact, and those inners hold byte-exact contracts,
the blend precedent), tonemap (whole-work-tile before the crop-out —
per-pure-pixel so it equals the CPU's per-pixel call; sanitization stays
CPU), and ordered-Bayer dither (the only dithered call site; FS stays CPU)
now dispatch on GPU behind GPU-prefer, sharing ONE device handle inside
`PhaseEGpuPixelStages` (unlike warp/blend's separate handles: their support
conditions are genuinely independent, these three key off the same gate and
scope; fallback stays per-stage), telemetry as `gpu_fill/gpu_tonemap/
gpu_dither` under the ADR-0027 contract, and CPU fallback that degrades
per-stage without killing the render. Anti-vacuous gates are
mutation-proven; the end-to-end combined bound is max ±1 (warp's
hardware-sRGB ±1 and blend's f32 accumulation dominate; fill/tonemap sit
~1e-7 linear, dither is byte-exact); an adapter-independent fallback gate
(unknown device id) proves byte-exact CPU rendering with honest telemetry.
Deferred: `run_report.gpu` surfacing of the four non-warp stages
(cross-crate, one "complete the GPU surface" item); rgb16/f32 GPU
fill/tonemap (reopen with the fused v2 kernel).

## ADR-0030 — CPU clean-up and the max-flow runaway that exhausted memory (2026-10-14)

**Context.** The CPU items of ADR-0029 (the measured CPU-side
surprises) plus a production incident: running the new seam suite caused
three machine collapses (unbounded allocation → swap → disk full).

**Root cause of the collapses.** The in-flight Boykov–Kolmogorov
implementation's adoption phase accepted any same-tree neighbor as a new
parent *including other queued orphans*; two adjacent orphans could adopt
each other, forming a parent-chain cycle. The augmenting-path walk
(`path.push` per step) then never terminated — unbounded memory growth
(46 GB observed), swap filling the disk, machine death. The randomized
medium-grids energy gate tripped it; the code had never successfully run.

**Fix (proven).** BK's dist discipline: growth assigns
`dist[child] = dist[parent]+1`; adoption requires
`dist[candidate] < dist[orphan]` and recomputes dist from the actual parent
arc; freeing invalidates. Chains are strictly decreasing toward the root by
construction → acyclic → walks bounded. Additional hardening: duplicate
orphan-queue entries are skipped (a node can be pushed once as a saturated
path arc's child and again in a freed-node cascade — the freed node's
cascade already ran); the augment walk carries a hard `steps ≤ nodes` bound
so any future invariant break fails loudly instead of eating memory. All
22 seam tests green including the BK-vs-EK energy-equality suite (peak RSS
< 10 MB, was unbounded); end-to-end export with mincut_band=256 is
byte-identical between the old and new solvers.

**Measured wins (honest).**
- The **324 s min-cut pathology did NOT reproduce** on the available
  fixture (full-res real-boat export, mincut_band=256: old code 90 s ≈ new
  code 85 s, byte-identical outputs). The original fixture shape is lost,
  so the algorithmic win (per-component tight boxes ≤ whole-canvas box;
  BK beats EK on the band graphs) is correctness-proven and
  asymptotically-justified but its dramatic end-to-end case is
  unreproducible — the component-box decomposition is kept regardless
  (strictly less work by construction).
- The **seam owner-query memo** (canvas-sized lazy cache of the
  `has_transition_near`/owner `nearest_other_distance` pair that every
  contributing image recomputed per pixel) and the **parallax enabled
  hoist** landed byte-identical (core lib 608 green; gpu_parity 5/5;
  real-photo gate at the recorded 1.769 px).

**Remaining from the roadmap:** wave-2 residual (deghost bias — deferred
with measured justification: +0.28 s at 1/8 res), conditional hard-kernel
items (GPU fast seam / max-flow — gated on interactive seam editing and
the CPU-rewrite question, now moot for the boat-class fixtures), and the
fused tonemap+encode+dither v2 kernel.

## ADR-0031 — The fused pixel-stage kernel and the inverse-threshold sRGB encode: byte-exact GPU u8 output, measured (2026-10-14)

**Context.** ADR-0029's v2 fast-follow: fuse tonemap + ordered-Bayer dither
+ the u8 encode into one dispatch. The documented blocker — GPU SFU `powf`
noise at quantization boundaries — turned out to be misattributed: an
**exhaustive sweep over all 1,065,353,217 f32 inputs in [0,1]** showed the
best double-single Dekker `powf(1/2.4)` chain (the PE renderer's technique)
produces only **6 byte flips vs the CPU encoder — and each is libm's own
~0.5-ulp error** (proof case: x=0.23264079 → true 0.5446520150, Apple libm
0.5446519852). No portable GPU computation can replicate libm's error
pattern, so *computed* exactness is unreachable — on any implementation.

**Decision.** The byte map is a monotone step function of x, so the GPU
evaluates it **exactly by table**: per encoding (Off + 64 Bayer phases ×
255 levels, ~66 KB), thresholds `t[k]` = the smallest f32 whose CPU
encode+quantize yields ≥ k, built once per process by bisection over f32
bit patterns against the REAL core encoders (each threshold verified
`f(t) ≥ k > f(t−1ulp)`, rows monotone). The WGSL reproduces the byte with
a fixed 8-iteration binary search — comparisons only: no transcendental,
no SFU, no fma-contraction surface, adapter-independent by construction.
Validation: exhaustive sweep **0 flips** (chunked 2^24, ~200 MB peak RSS)
on both arms; every threshold of every phase swept ±8 ulp; sRGB branch
±4096 ulp; 1M randoms; NaN/±Inf/denormals. The sweep is repeatable via
`cargo test -p panobella-core --features gpu --test gpu_encode_sweep --
--ignored` (candidate for the self-hosted gpu-parity workflow).

**Fused kernel.** One dispatch per crop window: tonemap (verbatim
separable-kernel ops) → table encode → OrderedBayer/round quantize →
packed RGBA8 with coverage alpha. Eligibility gates (ViewTransform::None +
BT.709 primaries + Off/OrderedBayer8); tile-level disable-on-failure falls
through to the unchanged separable path; the separable kernels remain as
parity references (composition gate: fused output == separable-Tonemap →
CPU encode/dither, byte-exact). Measured: fused 9.9 ms vs three-stage
50.8 ms on a 2048×256 tile (dev profile, M1) — **5.1× faster**; the CPU
powf encode loop was the dominant per-tile cost. End-to-end bytes stay at
the documented ±1 (warp hardware-decode + blend f32 accumulation dominate;
the encode adds zero flips). Deferred: encode-only engagement for the
default no-tonemap render (that is the historical
byte-identity-gated path), AcesFittedSdr/non-BT.709 primaries, rgb16/f32
GPU stages.

**Deghost bias port (library, not wired).** The last streaming kernel is
ported as a proven library (`render_kernels/deghost_bias.rs`): selection
outputs (median, ghost k-th, preferred index incl. lowest-index tie rule)
bitwise-equal to the CPU, floats ≤2.1e-7, deterministic, host-side shape
rejection → Err → CPU fallback. Honest perf verdict: deghost is ~90% f64
projection/gather which stays CPU by the no-rewrite rule (an f32 gather
flips selection labels, breaking the bitwise contract), so the GPU
consensus stage is at best break-even at 1/8 res — **CPU remains the
shipped path**. Hygiene note: the
CPU path has a latent panic (`sorted[0]` with zero-visibility pixels at
`min_views == 0`) — guard in a hygiene pass.

## ADR-0029 addendum (2026-10-14) — correctness backlog hygiene

BA hot loop: pair observations and the V1 refit schema are now built once
and *lent* to the optimizer (`objective_tracks_v2_with_pairs`,
`v1_refit_rotations_with_schema`); accepted steps are bit-identical (probe
dumps identical f64 bit patterns; objective bit-pinned), ~10-11% faster on
the reference fixture in DEBUG. Template saves and tile-store meta.json
writes are atomic (temp + fsync + rename; panobella-storage implements
its own atomic helper — project→storage layering forbids reuse, semantics
mirrored). QTVR's trailing unwrap replaced with explicit errors (happy
path byte-identical).

**ADR-0031 addendum (2026-10-15) — the fused encode engages for default
renders** (decision): fused eligibility is now table-eligibility
alone (ViewTransform::None + BT.709 primaries + dither Off/OrderedBayer8);
tonemap is optional via the kernel's existing `tm_enabled=false` identity
arm (byte-exact-pinned — it *is* the CPU's None treatment, not an
approximation). Default renders (no tonemap, dither Off) therefore take
the fused path with the Off row reproducing CPU round-to-nearest bytes;
end-to-end bound unchanged (max ±1, warp/blend-dominated; the encode adds
zero flips). New dedicated `gpu_fused` telemetry slot with the ADR-0027
contract (the default render has no separable stage to carry the marker);
anti-vacuous default-render gate added. Outstanding: surface `gpu_fused`
through the run_report/desktop IPC (folds into the GPU-surface item).

## ADR-0032 — Seam constraints (E1) and the rig-prior one-shot solve (2026-10-16)

**Seam constraints (epic SEAM_EDITING milestone E1).** Paint-based HARD
label pins, canvas-space, stored as a content-addressed sidecar PNG
(R/G encode label+1, 0 = free) mirroring the mask-asset pattern. Pins are
enforced at every solver stage: greedy init skips their cost evaluation,
ICM sweeps never relabel them (they remain neighbors for routing),
cleanup freezes them (small-stroke deletion is impossible), and min-cut
pins via **saturated terminals** — mechanism decided by test:
`pin_capacity = 3n·2^31+1` dominates the ±(2^31−1) quantized non-pin
budget with no reachable i64 overflow (checked construction), and
`apply_cut` refuses pinned writes so correctness never rides on the
arithmetic alone. The gated energy invariant: pins respected at every
stage boundary + per-stage descent on the **constrained** energy +
byte-identity (and identical cache keys) when constraints are empty.
Invalidation rides the seam cache key only — camera solutions and the BA
inputs hash are deliberately untouched. `SEAM_FINDER_API_MAJOR` bumps 1→2
for the `SeamContext.constraints` field (plugins MAY
ignore constraints). E1-scoped exclusions: constraints don't remap to
patch coordinates or stereo per-eye re-solves; simple seam mode ignores
them by contract.

**One-shot rig-prior solve (dual-fisheye 360°).** The generic free solve
of two opposite-hemisphere fisheye eyes is degenerate (diagnosed on the
committed dataset: a ~180° roll at a swept focal that misreads the eyes
as narrow rectilinear views — "Alignment successful" at 0.93 px while the
output is a 255-px sliver of a 4312-px canvas). The solve therefore treats
the known rig geometry as the answer and CPs as corroboration only: poses
seeded at the configured yaw offsets, keypoint matching band-gated to the
geometrically plausible shared ring, a CP-only Kabsch refinement adopted
only within `prior_consistency_tol_deg` (30°) of the prior — provenance
(`RigPrior`/`RigPriorRefined`) is first-class in stats. Two bugs fixed en
route: the CLI's `--fisheye-model circular` default was rejected by the
preset match, and generated dual-fisheye masks had inverted polarity
(center-255-as-include vs the repo's red=exclude convention) which blacked
out the lens center at render; masks now use exclude polarity with the
circle centered on the principal point. The gated synthetic dataset
proves: solve == known rig geometry, fisheye lens on every solved camera,
full-360 render coverage 98.45% up to the rig's geometric blind band.

## ADR-0033 — Hygiene batch: the atomic-replace cargo cult, a deghost panic guard, and the forbid sweep (2026-10-16)

- **`std::fs::rename` replaces existing files on Windows** (MoveFileExW +
  MOVEFILE_REPLACE_EXISTING). The panobella-cache remove-then-rename
  fallback built on "Windows can't replace" was cargo-cult — and worse, it
  was not Windows-gated: it fired on any rename error anywhere and could
  delete the destination then fail the second rename (a non-atomic
  destination-destroy window that also could not rescue AV/lock cases — a
  sharing violation blocks remove exactly as it blocks replace). Fallback
  deleted; single rename + reasoning recorded. The project crate's
  MoveFileExW wrapper stays: its only delta is MOVEFILE_WRITE_THROUGH
  durability, which std cannot express. If Windows CI ever shows a real
  sharing violation, the answer is retry-with-backoff — never
  delete-then-rename.
- **Deghost zero-visibility panic guard**: `min_views == 0` never means
  "accept an empty consensus" — pixels with zero visible views keep the
  canonical skip state (all-zero maps + `u16::MAX` preferred) regardless
  of the minimum; the guard floors the cull check at 1 view. The GPU
  runner's Err-reject at the same boundary remains a strict contract.
- **`forbid(unsafe_code)`**: added to panobella-diagnostics,
  panobella-metrics, panobella-storage (all suites green).
  panobella-tests is infeasible crate-wide (the big-pano harness's RSS/
  disk preflight needs libc FFI with no std surface) — recorded rather
  than forced.

**ADR-0031/0033 addenda (2026-10-16) — seam-editing epic functionally complete
(E1-E3); E4 measured NO-GO; the deghost GPU reject superseded by skip-state
parity; TS surface added.**
- **E2/E3 shipped**: a Seam toolbar tool in the PE (paint per-image
  ownership strokes; eraser; stroke = one IPC call = one undo entry, dab
  cap 8192), constraint overlay in engine settle frames + a live affine
  SVG layer, seam-off guard with an enable hint, sidecar persistence
  (save/load round-trip pinned), automatic re-solve via E1's cache-key
  invalidation with a Re-solving indicator, a committed golden dataset
  (`seam-constraints-2`, 1024-pixel pin gate through the render path,
  non-vacuous), and `validate` sidecar checks.
- **E4 verdict (release-measured)**: constrained seam solves cost
  +1.6-3.5% across 0.2-18 MP; 18 MP constrained = 8.9 s against the
  epic's <=30 s budget and the PE-preview class runs ~190 ms against <=2 s
  — the CPU solve with constraints is fast enough that **the GPU
  fast-seam port has no remaining justification**. ADR-0029/0030's
  conditional is closed by measurement (DEBUG + RELEASE tables in the
  epic).
- **Deghost GPU contract**: the `min_views=0` Err-reject is superseded by
  skip-state parity (one WGSL guard mirroring the CPU's 1-view floor;
  byte-parity at dev 0.0 / ghost 8e-8); `Err` is reserved for physical
  limits. ADR-0033's "remains a strict contract" sentence is superseded
  same-week.
- **TS surface**: `GpuRenderDiagnostics` now mirrors the full run-report
  GPU snapshot (`stages` array + per-stage `fused` marker) with a contract
  vitest; UI chips are open.

## ADR-0021 addendum (2026-10-12) — the CMTime motion-trailer premise resolved to a research negative

The deferred "Apple CMTime motion trailer" was audited and closed: **the
artifact does not exist**. ExifTool's complete, current inventories show
(a) JPEG trailers exist only for Vivo/OnePlus/Google (Trailer.pm — no
Apple family), and (b) the Apple maker note contains no motion payload —
CMTime appears only as tag 0x0003 `RunTime`, a binary plist of a boot-time
timestamp, and Live Photos pair a separate `.mov` via 0x0011
`ContentIdentifier`; the `Sphere*` tags (0x000d/e/0x10/0x13) are
unknown-semantics status ints with no payload. Trailer-appended "motion
photos" are an Android-vendor pattern (Google/Samsung/Vivo/OnePlus). What other programs describe as reading iPhone accelerometer and compass data is fully covered by the channels ADR-0017/
ADR-0021 already implement (AccelerationVector + GPSImgDirection +
apple-fi/GPano XMP). Reopen only if a real iPhone JPEG shows post-EOI
bytes or ExifTool documents a `Sphere*` payload. The ADR-0021 channel
audit is therefore complete.

---

## ADR-0034 — Retire the OpenCV feature — single pure-Rust detector path

- **Date:** 2026-10-18
- **Status:** Accepted (implemented)
- **Tags:** core, alignment, architecture, ci
- **Supersedes:** ADR-0002's optional-OpenCV linkage (the ADR's own
  "Reversible" clause is the mechanism; the ADR text above is unchanged).

### Context

ADR-0002 adopted OpenCV **only** for feature detection as a bootstrap,
explicitly marked **Reversible**, with pure-Rust detection "sequenced later",
and explicitly rejected shipping the full OpenCV stitcher
(`stitcher_opencv.rs`) as the product (kept only as an escape hatch). The
reversal happened: 2026-09 the pure-Rust ORB
(`alignment/features_orb.rs`, `FeatureDetector::OrbRust`) became the
default-build path and OpenCV was demoted to an "optional higher-quality
option". Reasons for the retirement (2026-10-18):

- **No shipped artifact enables it.** CLI default features `["mock"]`,
  Tauri desktop default `[]`, engine/pipeline default `[]`. The feature ran
  only in the CI `opencv` job and manual local builds.
- **No measured quality advantage on our gates.** real-boat-fullres ORB
  1.77 px vs AKAZE 2.24 px; real-newspaper needs the 10 px threshold in both
  builds; SIFT (`OPENCV_ENABLE_NONFREE`) was disabled in the repo's own
  pinned build (`infra/opencv/build/README.md`) anyway.
- **Three uncoordinated OpenCV versions** were in play: CI apt
  `libopencv-dev` (4.6.x), the `infra/opencv/` pin (4.10.0, used by no
  workflow), and local brew `opencv@4` (4.14.0). The opencv-build pixel
  baselines were therefore implicitly pinned to CI's apt version and could
  not be regenerated faithfully on developer machines.
- **Architecture:** the sanctioned path for alternative detectors is the
  external `cpgen:*` CP-generator adapter mechanism (see AGENTS.md
  "Interop / automation notes"), not linking OpenCV into core.
- **The one real cost:** the AKAZE path was a second, differently-shaped
  feature distribution hitting bundle adjustment; it once caught a real
  solver bug (2026-10-01 fullres focal-sweep failure → ADR-0009's
  boundary-triggered rescue pass; ORB stayed byte-identical). Mitigation:
  that failure mode has its own 5 px fullres gate, and a replacement
  differential signal (ORB parameter-perturbed run or solver-targeted
  synthetic datasets) is `real-boat-orb-perturbed`.

### Decision

Remove the optional `opencv` feature entirely:

- Cargo: the `opencv` feature + optional dependency in `panobella-core`
  and every forwarding feature (cli/pipeline/diagnostics/tests/tauri); the
  workspace dep entry; `panobella-opencv-probe` deleted.
- Source: `stitcher_opencv.rs` deleted; `Error::OpenCv` removed;
  `stitch_images` dispatches to the mock backend unconditionally;
  `features.rs` loses the `detect_opencv` branch (the `FeatureDetector`
  enum variants and the deterministic grid mock detectors
  `detect_orb`/`detect_akaze`/`detect_sift` and their tests are KEPT —
  AGENTS.md forbids simplifying the mocks away); every
  detector-default/`cfg(not(feature = "opencv"))` branch collapses to the
  single OrbRust-default truth.
- Baselines: the per-build dual files collapse — for real-boat,
  real-boat-fullres, real-newspaper, real-prague, synthetic-photo-multirow,
  synthetic-photo-parallax, synthetic-photo-rolling-shutter the
  opencv-build `panorama.png` is deleted and `panorama.orb-rust.png` is
  renamed to `panorama.png` (bytes unchanged, no regeneration): single
  canonical baselines of the only real detector's pixels.
- CI: the `opencv` job is deleted; its every-push keystone real-photo +
  synthetic gates and the quality-lab artifact upload are re-homed ungated
  into a default-build `real-photo-gates` job (ADR-0001's "wired ungated
  into CI" is preserved); the weekly `baseline-suites` job keeps the full
  catalog including real-boat-fullres.
- Infra/scripts: `infra/opencv/` deleted; `setup_env.sh` drops the
  libopencv-dev / opencv@4 lines.
- `--ba-backend` loses the legacy `opencv` alias (it always mapped to the
  in-process Rust solver); the value is now `inproc` (also the default).
- Future alternative detectors enter through `cpgen:*` external adapters,
  not through linking a vision library into core.

### Consequences

- Simplification: no optional heavy dependency, no feature-unification
  trap (the AGENTS.md gotcha is gone), one detector truth in every
  caller, single canonical baselines, one fewer CI job.
- The lost AKAZE differential signal is mitigated (5 px fullres gate + the
  backlog item); until that lands, solver regressions of the AKAZE-caught
  class are caught only if the ORB path trips its gates.
- The `akaze`/`sift`/`orb` detector names now ALWAYS mean the
  deterministic synthetic grid fixtures (as they already did in default
  builds); the CLI `--detector` surface is unchanged, its help text no
  longer mentions OpenCV, and `orb_rust` is the unambiguous real-detector
  choice. OpenCV-format lens-profile import/export (a JSON data interop)
  and the OpenCV-sourced boat/newspaper test-photo provenance attributions
  are unrelated to the retired feature and remain.
- Historical ADR-0002/0003 text and the recorded dual-build measurements
  in release notes stay untouched as history.

## ADR-0035 — Render sub-stage progress: tile-completion fractions inside the render stages (2026-10-26)

- **Date:** 2026-10-26
- **Status:** Accepted (implemented)
- **Tags:** core, pipeline, desktop, progress

### Context

The 2026-10-23/24 desktop UX review found long renders pinning the job
progress bar at one value for the whole render stage: `render_final` and
`render_preview` each reported exactly once, at stage start, because the
entire tile loop hides inside one core call
(`render_quality_to_output*`), and the in-core loop had no progress
surface at all.

### Decision

`panobella-core`'s `render_quality_to_output_inner` takes an optional
`tile_progress: Option<&mut dyn FnMut(usize, usize)>` (tiles completed,
tiles scheduled) and reports between chunk iterations; the
`*_with_diagnostics` / `*_filtered_with_diagnostics` /
`*_ordered_tiles_with_cancel_and_diagnostics` entry points gained the
trailing parameter (all callers are in-repo). `panobella-pipeline` maps
the fraction onto the existing stage id's band —
`p = (stage_base + frac) / total_stages` for `render_final`
(`run_final_render_stages`) and `render_preview` (`compute_preview_render`)
— so **stage ids, stage boundaries, and the stage-label table are
unchanged; only `p` moves continuously inside the render band.**

### Consequences

- Pure observation: the callback never influences tile order, output
  bytes, or cancellation. A render with a reporter attached is
  byte-identical (unit-tested in `final_render_quality`).
- The RGBA8 final path and the preview path report sub-stage progress.
  The RGB16/RGB-f32/stereo render entries keep stage-level progress
  (deliberate: their in-core entries have no progress parameter yet; add
  one there before wiring the desktop's 16-bit/HDR create jobs the same
  way).
- The post-render PNG/JPEG encode remains a short dead zone after the
  bar reaches the top of the render band; if it ever matters, report it
  as a separate desktop-side stage id rather than bending the pipeline
  stage semantics.

## ADR-0036 — macOS native-termination bridge: AppKit `terminate:` joins the Tauri dirty-guard (2026-11-03)

- **Date:** 2026-11-03
- **Status:** Accepted (implemented; native AppleEvent quit verified against the built app)
- **Tags:** desktop, tauri, macos, lifecycle

### Context

The inherited custom Quit menu / Cmd+Q flow routes through
`RunEvent::ExitRequested` and the dirty-project guard, but the Dock menu Quit,
logout/restart, and the standard `quit` AppleEvent all enter through AppKit
`terminate:`. Tao 0.34.5's bundled delegate class (`TaoAppDelegateParent`)
implements `applicationWillTerminate:` but **not** `applicationShouldTerminate:`,
so those paths take AppKit's default `NSTerminateNow` and kill the process
without ever consulting the unsaved-changes guard.

### Decision

`crates/panobella-tauri/src-tauri/src/macos_terminate.rs` adds
`applicationShouldTerminate:` to the existing Tao delegate class at runtime
(objc2 0.6, `class_addMethod`, installed right after builder construction before
the event loop runs). The IMP **always declines** AppKit's termination
(`NSTerminateCancel`) and instead calls `AppHandle::exit(0)`, so every quit path
— menu, Cmd+Q, Dock, logout, AppleEvent — passes through the same
`RunEvent::ExitRequested` guard (prompt → cancel/discard → `app_quit_confirmed` →
clean Tauri exit). Routing the confirmed case through Tauri too (rather than
replying `NSTerminateNow`) is deliberate: Tauri's own teardown must run in both
cases, keeping one exit path to test.

Consequence to document: with a dirty project a logout is aborted until the user
confirms (AppKit treats `NSTerminateCancel` as "this app prevented logout");
after confirmation the app exits itself and logout can proceed. A clean project
exits immediately.

Fallback policy (upstream-proof): if a Tao upgrade renames the delegate class the
install logs a loud warning and degrades to pre-bridge behavior (no crash); if
Tao grows its own `applicationShouldTerminate:` the install detects the existing
selector and leaves upstream behavior in place. Revisit this module whenever
`tao` in `Cargo.lock` changes. Headless unit tests pin the method addition,
idempotence, missing-class reporting, and the no-app-handle IMP fallback
(`NSTerminateNow` before startup completes).

### Consequences

- Verified natively (dev bundle, isolated `PANOBELLA_CONFIG_DIR`, quit driven by
  the real AppleEvent — the same `terminate:` entry the Dock Quit uses):
  dirty project + quit → guard blocks, dialog shows; Cancel preserves the dirty
  project; repeated quit re-prompts (no stacked dialogs); confirm exits cleanly;
  clean project quits immediately with no prompt; hide-on-close → Dock reopen
  (`reopen` AppleEvent → `RunEvent::Reopen` → window restored); quit after
  reopen exits cleanly; SIGKILL remains uncancellable (expected) and leaves the
  on-disk project intact for the next launch.
- Not automatable here: a real Dock-menu click (the Dock menu is not scriptable;
  the AppleEvent used is the identical NSApplication entry point) and
  logout/restart (not tried). Manual procedure:
  with a dirty project choose Dock → Quit or  → Log Out; expect the
  unsaved-changes prompt (logout aborts until confirmed).
- One bridge is installed per process; the eprintln diagnostics are deliberate
  and greppable in support logs.

## ADR-0037 — Radtan valid-domain guard: reject folded bearings instead of blending mirrored ghost content (2026-11-03)

- **Date:** 2026-11-03
- **Status:** Accepted (implemented on CPU, GPU, GL preview, TS port and BA; suite green)
- **Tags:** lens, render, warp, alignment, determinism

### Context

`project_bearing_to_pixel_radtan` had only a `b.z <= 1e-9`
cull. With negative k1 (barrel — the usual BA result for wide lenses) the
radial map `r·D(r²)`, `D(t) = 1 + k1·t + k2·t² + k3·t³`, folds: bearings far
outside the FOV land back inside the frame with positive blend weight
(k1 = −0.3 folds the ≈46.6°..61.3° band into a typical 640×480 frame; past the
D-root ≈61.3° they mirror to the opposite side). CPU/GPU/GL share the math, so
the parity gates cannot catch it — only an explicit invertible-domain policy
can.

### Decision

A per-lens valid domain, documented in the module-level notes of
`crates/panobella-core/src/lens/model.rs` and mirrored verbatim on every
surface (the guard contract comment travels with each copy):

1. **Radial invertibility:** the two radial Jacobian factors must stay
   strictly positive — `D(t) > 0` (no flip through the origin) and
   `d(r·D)/dr = 1 + 3k1·t + 5k2·t² + 7k3·t³ > 0` (strict monotonicity; its
   first positive root is the fold peak).
2. **Tangential invertibility:** the full radial+tangential 2×2 Jacobian must
   be positive definite (det > eps, J11 > 0, J22 > 0). It is symmetric, so PD
   makes it a P-matrix and Gale–Nikaido gives global injectivity on the
   convex domain disk — a purely tangential fold cannot hide behind a radius
   bound.
3. **Practical frame:** the distorted landing must stay inside the
   principal-point-centered corner disk `(cx/fx)² + (cy/fy)²` ×
   `(1 + RADTAN_DOMAIN_FRAME_MARGIN = 1.02)²`. The pixel rectangle inscribes
   that disk, so no in-frame sample is ever rejected — legitimate calibrated
   FOV is preserved; only extrapolated bearings beyond any real pixel are
   refused. Fisheye paths skip this disk (their coverage contract is the
   image circle θ ≤ fov/2 on the angle-domain radius) but apply 1+2 on it.

Rejection contract: forward projections return `None` (CPU) / zero coverage
(GPU `warp_sample.wgsl`, GL preview `gl/shaders.ts`) / `null` (TS
`math/lens.ts`) instead of a folded landing; the inverse
(`bearing_from_pixel_radtan`) resolves only the monotone branch, and pixels
with no preimage (dead zone beyond the fold peak) return no bearing.
`undistort_radtan` (public signature change: now `Option<(f64, f64)>`) is a
residual-checked damped Newton on the analytic Jacobian — the audit's Low
finding "unguarded 10-step fixed-point iteration" is retired in the same
policy; `k = p = 0` inputs are bit-identical to the legacy loop.

BA scoring follows ADR-0010 conventions: a projection the guard rejects is
invalid exactly like a behind-camera point (the `INVALID_REPROJECTION_ERROR_PX`
sentinel), never a silently cheap residual and never an abort —
`reprojection_error_px_for_schema_v1` scores the sentinel, and
`objective_tracks_v2_with_pairs` / `solve_observations_tracks_v2` price
non-invertible bearings out of the coordinate descent / metric.

### Consequences

- Rendering, previews and control-point tooling can no longer emit mirrored
  ghost content from a folded radtan polynomial, on any backend.
- Legitimate FOV is provably preserved: every in-frame distorted landing lies
  inside the practical disk by construction (rectangle ⊂ disk), and pincushion
  lenses (`k1 > 0`, monotone for all r) keep corner rays.
- The bit-stability objective pin was re-derived (the old fixture's 90°-yaw
  camera generated off-frame bearings at f=400, which now correctly score the
  sentinel and would have pinned a constant); the fixture generates in-frame
  geometry at per-group focals so the pin still exercises real residual
  arithmetic.
- Independent geometric regressions (not round-trips, not CPU/GPU agreement)
  cover: center/mid-edge projection, the k1 = −0.3 fold band rejection, a
  numeric-monotonicity-scan oracle for a mixed-sign k set, pure-tangential
  folds, pincushion corner preservation via independent bisection, the
  inverse monotone-branch/dead-zone policy, fisheye angle-domain folds, and a
  real-GPU-execution no-coverage test with an anti-vacuous ghost-pixel count.
- Known limitation: `D > eps && monotone > eps` marks the exact fold-radius
  bearing invalid (measure-zero boundary) and a lens whose distortion makes
  the whole frame non-invertible renders empty rather than partially — both
  are honest failures, not ghost content.

## ADR-0038 — Parallel tile rendering in the u8 quality render; sequential GPU stages (2026-12-03)

The u8 quality render's tile loop runs on a worker pool
(`QualityRenderParams::render_threads`, deliberate default
`default_render_threads()` = `available_parallelism().min(6)`, never an
environment variable). Tiles are pure functions of immutable inputs, so the
pool is byte-identical to the historical sequential loop — verified by
SHA-256 replay of every established export.

Pinned to the sequential loop, by design:

- **Any active GPU stage** (warp, blend, fill/fused/tonemap/dither): their
  first-failure disable, the once-per-render parity gate and the tiles_gpu/
  tiles_cpu telemetry are order-dependent render state. A GPU-active render
  keeps the legacy loop; desktop GPU pipelining stays the separate scorecard
  lead. Passing no bundle (`None`) is exactly "GPU inactive", which is also
  why the pool requires every GPU context to be `None` before engaging.
- **The caller's `cancel` closure** is `&(dyn Fn() -> bool + Send + Sync)`
  and is polled on every pull attempt by whichever worker pulls it: once
  per dispatched tile, plus one final attempt per worker when the dispatch
  is exhausted (so up to `render_threads` more polls than the sequential
  loop's one-per-tile). The in-repo cancellation/resume tests fire after a
  threshold rather than counting exact totals, so this is compatible with
  every current caller; a caller that needs a strict call-count contract
  passes `render_threads = 1`. **The `tile_progress` callback**
  (dyn FnMut, not Sync) runs only on the calling thread; workers see an
  atomic flag, and progress reports the drained completed-tile count capped
  strictly below the scheduled total (the historical loop never reported the
  total itself — the caller's stage move owns that transition; monotonic,
  truthful, no ordering guarantee beyond that).
- **The seam-weight memo** is precomputed once (`SeamOwnerMemo::precompute`,
  a pure function of the seam map — identical values to the lazy fills) and
  shared immutably, instead of one racing or duplicated memo per worker.
- The tiled output, gradient-seam staging and hole-area recorder are shared
  behind mutexes whose critical sections are short disjoint-rectangle
  copies; `TiledOutput` gained a `Send` supertrait (every in-repo
  implementor is file/map/vec state).

The RAM-cap planner (`MemoryBudgetRequest::threads`) multiplies the per-tile
working set by the worker count so a capped render shrinks tiles or spills
deliberately; the big-pano stress harness keeps its RSS ceiling and
kill-resume byte equivalence (tiles are order-independent, resume re-renders
the same bytes). Greedy seam init and RAW decode also run on the rayon pool
under the same purity argument (per-pixel argmin / per-file decode), while
ICM sweeps stay sequential (neighbor-dependent by definition). The seam
solve's per-candidate recomputation of per-PIXEL context (plane axis, world
direction) is hoisted/memoized byte-identically: one-entry memo in
`MincutCostModel::project` (sequential model; RefCell), hoists in the ICM
candidate loop and via `InitCostModel::cost_at` for the greedy loop —
measured Dachterasse seam 40.2 -> 20.5 s with identical outputs (2026-12-04).

### Addendum (2026-12-07) — GPU stages run inside the pool

The "any active GPU stage pins the sequential loop" rule above is
withdrawn. It made the desktop's GPU-prefer default (ADR-0027) slower than
CPU-only: on real projects the GPU warp is always refused (crop/view
offsets or 16-bit RAW inputs), so only the blend and fused encode ran on
the GPU and the rest of the tile body ran on one core (VV-013: 60.9 s
GPU-prefer vs 34.5 s CPU).

- The mutable GPU state (`GpuTileBundle`) sits behind one mutex
  (`GpuShared`); the tile body locks it only around each GPU stage call,
  so warp sampling, CPU stages and output copies stay parallel.
- The first dispatched tile renders alone before the workers start, so
  the warp parity gate checks the same tile as the sequential loop.
- Any GPU stage error sets `failed`; the pool stops pulling tiles and
  every tile is rendered again on the CPU with the GPU stage counters
  reset. The output is therefore all-GPU or all-CPU and never depends on
  which tiles happened to finish before the failure.
- Byte identity pool vs sequential GPU render:
  `gpu_parity.rs::gpu_tile_pool_matches_sequential_gpu_bytes` (2 and 4
  workers, blend/tonemap/dither telemetry equal).
- Measured (M1, cold cache, `export --bundle pro`): VV-013 GPU-prefer
  27.1 s (was 60.9 s; CPU-only 35.2 s); VV-015 (RAW) GPU-prefer 560 s vs
  CPU-only 659 s. GPU and CPU outputs keep the documented ≤1-code blend
  difference.
- One driver for every output depth (same day): the RGB16 and RGB f32
  inners were near-copies of the u8 tile body (identical CPU paths; they
  lacked only the gradient seam and the GPU blend/pixel stages). They are
  gone; `QualityOutput` selects the depth and the per-tile encode/write.
  16-bit keeps GPU warp only, float keeps no GPU stage, gradient seam stays
  8-bit only. Verified byte-identical on VV-013 and real-boat (png16,
  tiff32f, png) plus the dataset suites; the float export runs on the pool
  (VV-013 tiff32f 99 s -> 47 s).

### Addendum (2026-12-09) — a multi-worker pool blends on the CPU

The 2026-12-07 measurement (GPU-prefer faster than CPU-only) predates the
CPU pyramid kernel rewrites and render rounds 1-4, which made the CPU
multiband blend several times faster. Every GPU blend call holds the one
`GpuShared` mutex, so the device blends the pool's tiles one at a time;
on the reference M1 the six CPU workers now outrun it on every scorecard
set. Cold `export`, CPU-only vs GPU-prefer before this change: Malaga 2.15
vs 2.30 s, Brava 3.9 vs 4.4 s, VV-037 4.4 vs 5.7 s, VV-013 5.0 vs 6.3 s,
Dachterasse 5.2 vs 7.2 s, VV-012 6.3 vs 8.7 s, VV-006 6.7 vs 8.8 s, VV-024
9.7 vs 13.2 s, VV-017 13.1 vs 18.1 s, Slovenia 12.1 vs 18.9 s. The blend was
the only GPU stage that engaged on these sets (no spherical projection, so
no GPU warp; view transforms refuse the fused encode).

- The u8 multiband / multi-res fusion blend runs on the GPU only in a
  single-worker render (`render_threads == 1`, the strict-cancel callers).
  A wider pool records `supported = true, enabled = false` with the
  fallback reason "gpu blend skipped: the N-worker CPU tile pool outruns
  the serialized GPU blend". GPU-prefer renders therefore match the
  CPU-only bytes wherever the blend was the only GPU stage.
- Warp and the pixel stages (fill/tonemap/dither/fused) keep their rules;
  they are unmeasured against the current CPU pool on real sets. Revisit
  them, and the blend, with measurements when a device that can blend
  tiles concurrently (or a much faster GPU) is in play.
- Tests: the GPU blend parity tests render with one worker;
  `gpu_tile_pool_matches_sequential_gpu_bytes` checks that pools of 2/4/6
  workers produce the same bytes and pixel-stage telemetry, and that the
  single-worker render still blends on the GPU.

### Addendum (2026-12-09) — eight workers, bounded by work-tile area

After the render speed rounds the seventh and eighth workers pay on the
usual 1536 px work tiles (1024 px tile + 256 px multiband halo) but not on
VV-015's 1920 px bright-handoff tiles. Three alternating cold runs each,
cap 6 vs 8: VV-035 6.27 -> 5.75 s, VV-024 8.98 -> 8.26 s, VV-017 12.45 ->
11.94 s, Slovenia 11.89 -> 11.70 s, VV-037 4.39 -> 4.24 s; VV-015 at a
plain cap of 8 went 34.2 -> 38.8 s (page reclaims 4.7M -> 7.4M).

- `DEFAULT_RENDER_THREADS_CAP` is 8. `render_workers_for` then limits the
  pool so `workers * work_tile_area <= WORK_PIXELS_IN_FLIGHT` (six 1920 px
  work tiles): VV-015 keeps six workers, the other scorecard sets get eight.
  Bytes never depend on the worker count (all compared sets identical).
- Peak RSS: VV-017 6.96 -> 6.66 GiB, VV-024 5.11 -> 5.94 GiB, Slovenia
  6.58 -> 7.16 GiB, all under VV-015's 7.7 GiB.
- The default tile-size rule keeps its twelve-tile threshold
  (`LARGE_TILE_MIN_TILES`), so the tile choice did not move with the cap.

## ADR-0039 — Camera-up auto-level: level metadata-free sets from the solved poses (2026-12-07)

**Context.** A fresh rotation-only solve has no gravity reference unless
every image carries roll/pitch metadata (ADR-0017) or the opt-in image-line
estimator finds one. Otherwise the world inherits the first camera's
orientation, so a first frame shot with a 13° roll rolls the whole
panorama by 13° (Slovenia; VV-012 10.7°,
VV-006 7.0°, VV-004 4.5°). PTGui's output for these sets fits the
assumption that the camera was held level on average.

**Decision.** After metadata leveling and image lines, a last-resort
`camera_up_fallback_plan` (core `alignment/metadata_placement.rs`) levels
the solved poses so the mean camera-up becomes world up: same shared
axis-angle world rotation as ADR-0017, cameras deviating >45° from the
first mean (zenith/nadir frames) are dropped from the estimate, skipped
below 0.05° or above 45° tilt, with fewer than two cameras, or when fewer
than half the cameras agree. Provenance records
`auto_level_source = "camera_up"`. It runs in both solve paths — core
`AlignmentPipeline` (`camera_up_level_fallback`, default on so framing
computed from its cameras agrees with a later pipeline re-solve; the CLI
turns it off for rigs, dual fisheye, straighten constraints, the level
second pass, fixed images and viewpoint) and the pipeline fresh-solve
(`level_from_camera_up`, same eligibility as the image-line pass minus the
images/pinhole requirements). `metadata_placement.auto_level = false` /
`--no-auto-level` disables it. Persisted camera solutions are honored
verbatim, so existing projects keep their orientation until re-aligned.

**Alternatives measured** (12 capture sets, angle between the candidate up
and the PTGui reference horizon): mean camera-up median 1.4° (worst 3.7°,
Slovenia); first-camera gauge median 4.0° (worst 13.2°); the null direction
of the cameras' right vectors (Hugin-style straighten) 3.6° median but
degenerate on narrow sets (VV-004 18.2°); the normal of the forward-vector
plane 4.1° median. On the seven sets with no line or metadata prior every
one improved.

**Consequences.** Pixels change for every metadata-free fresh solve;
regenerated baselines: real-boat, real-boat-fullres, real-boat-orb-perturbed,
real-newspaper, real-prague (sub-degree changes) and the two multi-row
synthetic grids, which are now symmetric about their true (level) horizon
instead of inheriting the first row's pitch.

## ADR-0040 — Compact sets frame rectilinear; float-exact project JSON (2026-12-07)

**Context.** A comparison on 17 sets measured PTGui's automatic
projection choice: rectilinear for every set up to about 119° wide
(VV-004 102°, VV-006 114°, VV-015 119°, VV-024 64°, real-prague 18°, a
portrait sweep), cylindrical from about 127° (Boat 141° up to Dachterasse
194°). `panorama::compute_output_frame` kept compact sets spherical unless
their spherical coverage fell to 0.95 or below, and kept portrait sweeps
(`lat > 1.2 × lon`) angular. On VV-004 that framing
covered 0.823 of the reference content. Separately, `align` persisted a camera
solution that `export` rejected on DNG sets: serde_json
without `float_roundtrip` re-parsed some f64 control-point coordinates one
ulp off, so `camera_solution.inputs_hash` (which hashes the canonical CP
JSON) mismatched after a save/load cycle and the render silently re-solved.
That gave a slightly different focal length, so framing and render came
from different solves.

**Decision.** (1) A set whose solved footprint spans at most
`COMPACT_PERSPECTIVE_MAX_FOV_DEG` (120°) in both longitude and latitude
always tries the rectilinear frame, including portrait sweeps, and takes it
unless it loses more than `COMPACT_PERSPECTIVE_COVERAGE_SLACK` (0.05) of the
spherical coverage. Wider sets keep the old rule: rectilinear only for a
measurable coverage gain, then cylindrical. (2) The workspace serde_json
dependency enables `float_roundtrip`, so f64 values survive a JSON round
trip bit-exactly; `panobella-project` pins this with
`camera_solution_inputs_hash_survives_a_json_round_trip`.

**Measured** (scorecard rerun 2026-12-07, all 17 established projects
re-aligned with ADR-0039 leveling; every export reused its stored solution).
New hfov against PTGui's: VV-004 101.9° (102°), VV-024 63.9° (64°),
real-prague 19.5° (18°). Reference content covered: VV-004 0.823 → 0.927,
VV-024 0.894 → 0.990, VV-035 0.882 → 0.975, VV-037 0.946 → 0.999,
real-prague 0.954 → 0.973. Details in
the 2026-12-07 measurements.

**Consequences.** Fresh `align`/`stitch` framing changes for compact sets.
Stored projects keep their editor framing until re-aligned. Regenerated
baselines (all now rectilinear): real-newspaper, real-prague,
synthetic-photo-multirow, synthetic-photo-parallax,
synthetic-photo-rolling-shutter. A
`float_roundtrip` parse is marginally slower than the default parser, which
is irrelevant at project-file sizes.

## ADR-0041 — Automatic vignetting for developed inputs; area-sampled, offset-aware fit (2026-12-07)

**Context.** The automatic vignetting solve ran only on RAW sets: the auto
gate rejected any input without sensor clipping data. PTGui corrects
falloff on developed files too. Its stitched Brava output is brighter
than its own single-frame render of the same TIFF by +0.03 EV at the frame
centre, rising to +0.64 EV at the corners. The 2026-12-07 scorecard's darker
Adobe RGB TIFF sets (VV-012 −14.6, VV-006 −4.5) carried that missing lift.
Forcing the existing estimator on those sets closed most of the gap, but
`auto` could not accept the fits. The overlap correspondences were single
points on textured content with 2–5 px of registration error, so only
25–40% of held-out samples agreed within 0.15 in log luma. The held-out
improvement therefore stayed under the 5% bar, and the half-stop cap on
similarly exposed sets rejected the curves the data supported.

**Decision** (`photometric/vignetting.rs`, `photometric_stage.rs`):
1. Each correspondence averages a 5×5 window of in-frame taps with a step
   of short side / 1000 (about 16 px on a 4000 px frame). The saturation
   test uses the window's per-channel peak.
2. Per-image log-gain offsets are solved jointly with the curve. They are
   eliminated by a Schur complement before the existing regularized solve,
   so a frame-level exposure error is no longer absorbed as falloff (pinned
   by `a_frame_level_error_is_not_absorbed_as_falloff`).
3. Validation compares against the best gains-only model and requires a 5%
   held-out improvement with residuals clamped both at 0.7 and at 0.3. A
   curve that only explains outliers is rejected: real-newspaper's uneven
   lamp light and Dachterasse's parallax fail this test.
4. The auto gate admits developed inputs; an empty sensor-clipping slice
   counts as "no RAW sources". The cap for similarly exposed sets rises from
   half a stop to one stop.

Cache versions: `vignetting:v6`, render tiles v68, preview v51.

**Measured** (all 18 scorecard projects re-exported, PTGui references
unchanged). Fits accepted on VV-006/008/012/013 (corner transmission
0.57–0.64), VV-017/024/035/037 and the real-boat artifact pass. Rejected
on Dachterasse and real-newspaper. Brava and real-prague have fewer than 4
frames, the minimum the auto fit requires. Absolute luma error against PTGui: VV-012 14.8 → 8.4,
VV-006 7.9 → 4.6, VV-013 5.6 → 4.9, VV-008 7.1 → 10.6 (it was already
5 levels brighter than PTGui; the corrected corners add to that); contrast
moves towards 1 on all four.

**Known limits.** Two-frame sets stay uncorrected. (The apparent
artifact/render disagreement on real-boat was a stale `vignetting.csv`
from an earlier export, see the addendum; the EMoR wash-out is
fixed.)

**Addendum (2026-12-07, `vignetting:v7`).** The auto fit now runs from
three frames: two overlaps already let the held-out validation judge the
curve. A validated curve whose darkest point exceeds the one-stop cap is
scaled to the cap (`cap_vignetting_curve`) instead of dropped, so a
strong but well-supported falloff still gets a stop of correction. Brava
(3 frames) now fits: absolute luma error against PTGui 5.8 → 3.2,
contrast 0.93 → 1.03, residual p50 4.7 → 3.7 px. The CLI export always
writes `vignetting.csv`, header-only when no curve applied, so a curve
left by an earlier export into the same folder cannot be mistaken for
the current render's. Render tiles v69, preview v52.

## ADR-0042 — Developed panoramas hold the median exposure; new projects keep the source white balance (2026-12-08)

**Context.** Two decisions were open. (1) With no
exposure reference, the solve fixes the panorama level at the first frame.
Developed (TIFF/JPEG) sets were re-anchored only when that frame would pull
the middle frames down by more than ¼ stop, and only from three frames, so
the output level depended on file order. (2) `wb_kelvin` is an absolute
adjustment: 5500 K multiplies blue by 0.87 and green by 0.93. New captures
from the CLI, desktop and daemon already default to as-shot (`0`), but the
SDK/Python path copied the first frame's EXIF Kelvin into `wb_kelvin`,
applying a warm cast on top of already white-balanced pixels.

**Evidence** (the 2026-12-07 scorecard exports, PTGui references
unchanged). Re-leveling each export's own gains to the median frame and
re-measuring signed luma against PTGui: on the 14 developed sets the mean
absolute luma error falls from 4.9 to 3.4 levels (8 better, 2 worse —
Slovenia 0.1 → 5.0, real-prague 2.7 → 5.2 — 4 unchanged). On the RAW sets
the same rule is worse (VV-015 −14.6 → −36, VV-035 +2.5 → +16), so RAW keeps
its existing anchor. The geometric mean scored the same as the median on
developed sets.

**Decision.**
1. Developed captures (`use_developed_exposure_reference`) with no
   reference image and no per-image gains anchor the level on the median
   exposure group, in both directions (`photometric/exposure.rs`; the
   pipeline's developed path still needs three or more 8-bit frames, so
   two-frame sets keep the first-frame level). RAW and referenced solves
   are unchanged.
2. Every new-capture path, the SDK included, starts at the source white
   balance (`PhotometricSettingsV1::for_new_capture`). Existing project
   files keep their authored `wb_kelvin` (an omitted field still reads as
   5500 K), so opening an old project never silently changes its colour.
   No relative-Kelvin reinterpretation: it would shift every authored value.

**Measured after the change** (re-exports with the new CLI, same harness): signed luma vs PTGui Boat +6.6 → −2.4, real-boat +8.3 → −0.5,
VV-006 +3.1 → +0.4, VV-012 −7.9 → −4.9, real-newspaper −8.7 → −6.7,
Slovenia −0.1 → +6.6 (8-bit DNG, takes the developed path); Malaga and
real-prague (two frames) unchanged. Total absolute error over the eight
sets 43.1 → 29.9. No dataset baseline changed (their gates are tolerance-
or geometry-based).

**Consequences.** Developed renders change brightness where the first frame
was not the median; the dataset suite passed unchanged. Remaining level differences on Slovenia and real-prague are
scene-dependent and tracked as open work.

## ADR-0043 — Coarse-grid render warp (2026-12-08)

**Context.** After the 2026-12-08 byte-identical speed work, the CPU
quality render still spent about a quarter of its worker time inverting the
output projection (trig) and projecting through each camera/lens, per output
pixel and source image. The map is smooth inside one source image, so interpolating it between grid nodes is enough.

**Decision.** `render/warp_grid.rs`: per tile, project the nodes of a
canvas-aligned 8 px grid exactly (unbounded: coordinates outside the frame
stay continuous) and interpolate source coordinates bilinearly between them.
Guards, per cell and image: all four corners projectable and the
interpolation within 0.05 source px of the exact projection at the cell
centre and the top/left edge midpoints, else the cell projects exactly;
cells entirely beyond one image edge are skipped only after passing the same
check (interpolation is convex, but a strongly bent map — vedutismo with a
view offset — can bring a cell's interior back into the frame; the unchecked
skip dropped three pixels in a GL-parity fixture); any interpolated
coordinate within 0.05 px of the image bounds
takes the exact projection, so the sample/no-sample decision is the exact
warp's at every pixel. The grid is canvas-aligned, so tile layout, worker
count and resume do not change pixels. Localwarp and per-pixel parallax
planes keep the exact path; the GPU warp and the seam solver are unchanged.

**Measured** (cold exports, against the exact warp): Slovenia max 2 / mean
0.005 code values, PSNR 71.3 dB, zero alpha changes; VV-012 max 1 / mean
0.006, PSNR 70.1 dB, zero alpha changes. Slovenia render 41.9 → 35.0 s.
The 50 regenerated GL-parity engine fixtures (synthetic lenses up to strong
k1, every output projection) moved by at most 10 code values, mean ≤ 0.007,
with no coverage change.

**Consequences.** Final-render bytes change by at most a couple of code
values; dataset gates are tolerance-based and passed. The exact path stays
for the cases above and is the reference in `warp_grid` tests.

**Addendum (2026-12-09): viewing-frustum skip.** On the cylindrical
scorecard sets (Slovenia, VV-017) more than half of all warp samples took
the per-pixel exact projection: cells far off a camera's axis fail the
0.05 px check because the rectilinear map curves sharply there, and every
pixel was then projected only to land outside the frame (Slovenia: 536 M
exact against 503 M interpolated samples). For pinhole cameras (no lens
model, no translation) a direction projects into the frame only inside the
frustum bounded by the four planes through the projection centre and the
frame edges. A cell whose angular extent (its radius to the corners and
edge midpoints, padded by half, plus 1e-3 rad) lies wholly behind the
camera or beyond one side plane is skipped, which is exactly the exact
warp's result there. The test runs before the check projections where the
old result could only be skip or exact. All 18 scorecard sets render
byte-identically; cold export Slovenia 14.6 -> 12.8 s, VV-017 15.3 ->
13.8 s, VV-024 10.5 -> 9.5 s, VV-012 7.3 -> 6.5 s, Dachterasse 6.2 ->
5.3 s, VV-008 5.8 -> 5.2 s; the wide-cylinder unit test drops from 14111
to 1379 exact cells with identical coverage at every pixel and tiling.

## ADR-0044 — Exact DNG WarpRectilinear from OpcodeList3 (2026-12-09)

**Context.** Phone DNGs (all five Samsung S23 scorecard sets: Malaga, Slovenia,
VV-004, VV-015, VV-017) carry the lens's distortion correction as a
`WarpRectilinear` opcode in `OpcodeList3` (tag 51022): `k = [0.978, 0.0740,
−0.0902, 0.0371]` around the optical centre (0.4935, 0.5167), about 2 %
radial, roughly 50 px at the corners of a 4000×3000 frame. ADR-0013's walker
read only OpcodeList1/2, and its payload parser expected an extra byte-count
field ahead of the plane count that real files do not have, so it never
decoded a real packet (only its own synthetic fixtures). These sets were
stitched from uncorrected frames: rotation-only alignment absorbed part of
the distortion into a wrong focal (2608 px instead of ≈2727 px) and left
7–8 px mean reprojection error, and the image-line leveller saw bent lines.

**Decision.**
- `dng_opcodes.rs` collects OpcodeList1/2/3 (`OpcodeLists`) and parses the
  spec payload layout (`[u32 planes][per plane 4 radial + 2 tangential
  f64][centre]`). List 3 wins over 2 over 1; the first `WarpRectilinear`
  record in a list wins.
- A packet maps to `EmbeddedLensProfile::rectilinear_warp`
  (`DngRectilinearWarp`: per-plane radial/tangential terms + centre); the
  decoder applies it exactly as the spec's destination→source map after
  demosaic/CA and before the colour matrix and orientation, with the `k0`
  scale (the camera's choice that keeps every sample inside the frame),
  per-plane channel warps for three-plane packets, edge-clamped bilinear
  sampling, the clipping mask following the green plane, rows in parallel.
  The ADR-0013 reverted-series mapping, its centre/K0/tangential gates and
  `revert_radial_series` are gone; `distortion`/`vignetting` stay in the
  profile schema for serde compatibility. Sanity checks only: centre inside
  the image, `k0` in [0.5, 2], 1 or 3 planes, identity packets yield none.
- A geometry-only embedded profile no longer suppresses the automatic
  vignetting fit (only a profile carrying vignetting does).

**Compatibility.** The profile is recorded at import (`align`, `stitch`,
desktop, SDK, batch via `summarize_input_metadata`) and is part of the
decode cache key. Existing projects recorded `embedded_lens_profile: null`
for these files and render byte-identically; re-importing picks the warp up.
No regression dataset uses DNG inputs.

**Measured** (realigned scorecard projects, same harness):
Robust control-point refit of the uncorrected projects (rotations + one
continuous focal, Cauchy-weighted), residual median / p90 in px:

| set | no warp | warp (shipped) | reversed warp |
|---|---|---|---|
| Slovenia (14) | 1.53 / 6.37, f 2493 | **1.37 / 4.86**, f 2711 | 1.84 / 7.99 |
| VV-015 (9) | 2.99 / 7.10 | **2.69 / 6.92** | 3.24 / 8.22 |
| VV-017 (14) | 4.31 / 11.14 | **3.94 / 10.20** | 5.06 / 13.30 |
| VV-004 (25) | 3.70 / 16.25 | 3.66 / 16.28 | 3.76 / 16.36 |
| Malaga (2) | 3.67 / 6.45 | 4.36 / 6.49 | 3.05 / 6.24 |

The warped focal (≈2710 px) is the main camera's 24 mm-equivalent focal
divided by `k0`; without the warp the solves land 8 % short. Distortion
self-calibration on the uncorrected frames fits k1 ≈ +0.19…+0.21, the sign
the opcode predicts. VV-004 is parallax-limited (p90 16 px either way);
Malaga's single overlap lets focal and rotation absorb radial terms. In the
realigned VV-017 render the dominant vertical edges lean 0.1° (2.4° without
the warp; PTGui's reference 1.9°), and the scale against PTGui's reference
moves toward 1 on Slovenia (1.098 → 1.042), VV-017 (1.085 → 1.030) and VV-015
(0.824 → 0.910).

## ADR-0045 — One set of new-project seam defaults for every entry point (2026-12-09)

**Context.** The desktop app has created projects with optimum seams
(graphcut, `seam_precision = -1`, `seam_mincut_band = 8`) and automatic
deghosting, and every desktop-made scorecard project renders that way. The
CLI (`align`, `stitch`), the SDK and the engine daemon still used the serde
defaults: seams off, deghost off. With seams off, an overlap is a plain
average weighted by a 32 px edge ramp. On Malaga (two frames, ~3000 px
overlap, CLI-made project) the left frame's right edge shows as a vertical
step down the sky, and drifting clouds double. The same project with
graphcut seams shows neither. A forced vignetting fit only reverses the step,
so the averaging, not vignetting, causes it.

**Decision.** `PhotometricSettingsV1::for_new_capture()` carries the
desktop's seam and deghost settings. The desktop session, CLI `align`/`stitch`,
SDK and engine all build new projects from it, and the `stitch` flag defaults
match (`--seam on --seam-mode graphcut --seam-mincut-band 8 --seam-precision -1
--deghost auto`). The serde defaults are unchanged, so existing project files
(which serialize these fields) and minimal JSON keep their meaning. With
`--project`, only flags that differ from the defaults override, so saved
projects keep their own seam choice.

**Consequences.** CLI-made projects render like desktop-made ones. A fresh
six-frame `stitch` of real-boat takes 1.6 s instead of 0.8 s (seams and
deghost). `--seam off` keeps the continuous blend.

## ADR-0046 — Capture-pass handoffs corrected before the blend (2026-12-10)

**Context.** The automatic capture-pass blend (`MultibandShadowLimit`, RAW
sets with a > 2x exposure spread and capture-pass motion; VV-015 on the
scorecard) ran a per-tile bright handoff after the blend
(`bright_handoff::correct`: per-plate sky fits, silhouette evidence,
highlight confidence, exposure-detail restore) plus a low-texture weight
softening. Their reach set a 448 px halo around 1536 px work tiles. VV-015
took 25.9-29 s cold against PTGui 12.27's 10.7 s, the last set slower than
PTGui. A floor probe showed the base render is not the problem: with the
handoff, the softening and the sky fields all skipped, VV-015 renders in
9.4-9.6 s. The visible defect the handoff exists for is one exposure step:
the darker capture pass shows grey cloud where the brighter passes clip
the same sky to white.

**Decision.** Correct that step at the source, before the blend. The
existing source-wide estimate (`capture_highlight_offsets`: one offset per
source from consistent smooth rim ratios on a 760 px spherical analysis)
is applied to every warped sample of that source
(`capture_highlight_boost` -> `bright_handoff::apply_highlight_offset`,
fading in over luma 0.14..0.29 so shadows and silhouettes keep their own
exposure). After the blend only `limit_blend_shadow_undershoot` runs. The
per-tile handoff, its `Support` halo arithmetic, the sky-edge plumbing into
the RAW-detail stage (`smooth_sky_chroma`) and the capture-pass softening
are removed. The capture-pass blend keeps the plain pyramid halo (128).

**Consequences.** VV-015: 8.5-8.9 s vs PTGui 10.5-10.7 s (alternating
cold runs, same output size). Its sky has no dark cloud patch and no
blue/white step behind the right canopy (HEAD showed one); canopy, trunk,
ground and horizon are unchanged in structure. The boost depends only on
the source sample, so output stays independent of the tiling. The other
14 scorecard sets render byte-identically. Projects whose sources get no
offset (no consistent rim ratio) now blend without any handoff correction.
Trade-off: the old handoff also restored thin dark detail present only in
the non-owning plate near its coverage edge (twigs that moved between
capture passes). The blend now shows such detail at reduced contrast
(`capture_pass_regression`: a twig 29 levels below the sky in the
composite, 8 after the RAW rolloff view, where it was held dark before).
On VV-015's canopy edges the result looked comparable to the old render;
bringing the restore back would need the per-plate extrema fields that cost
most of the old render time.

## ADR-0047 — DNG GainMap lens shading at decode; donor-first motion retry (2026-12-10)

**Note.** Partly superseded by ADR-0049 (matching runs on unshaded decodes).

**Context.** The per-set visual check against PTGui 12.27's references
(2026-12-10) found two exposure defects on the Samsung SM-S911B DNG sets:
a dark band through Slovenia's river and a bright arc in VV-017's sky,
plus dark frame corners in VV-004's sky. These phones store their lens
shading as four DNG `GainMap` opcodes (opcode 9, one per CFA phase, 13x17
grids, corner gains up to 4.9) in OpcodeList2; the decoder applied only
`WarpRectilinear` (ADR-0044). Without the maps the automatic vignetting
fit hit its two-stop floor and was then capped at one stop (ADR-0041), so
corners stayed up to a stop dark.

**Decision.** (1) The RAW decoder applies OpcodeList2 GainMaps to the
linearized, black-subtracted mosaic (or 3-channel data) before demosaic,
with the DNG SDK's coordinate convention (pixel centres relative to the
active area, bilinear inside the grid, clamped outside) and no clamp of
the result; the sensor-clipping mask is taken before the gains. GainMaps
in OpcodeList1/3 are not applied. (2) A source whose decode applied
GainMaps carries that fact (`SensorClipping::lens_shading_applied`), and
the automatic vignetting fit then stands down, as it already does for an
embedded vignetting profile: the camera's own map takes precedence. (3)
Automatic deghost: when a motion region joined at the wide margin has no
single source that spans it, the retry splits it at half the margin,
chooses each group's donor there, and then gives the group back its full
margin wherever that donor sees it (a later group's own region takes
precedence over an earlier group's margin). Before, the retry ran only on
the upright-cylinder path and kept the half margin, which cut through the
fringe of a moving subject.

**Consequences.** Slovenia's river is even; VV-017's arc is gone; VV-004's
sky corners are no longer dark. Applying the maps changed which motion
regions merge on VV-004, which before (3) dropped the dog's donor (doubled
head, cut log); with (3) the dog is whole. (3) also changes three non-DNG
sets for the better: Dachterasse's half-transparent chair is whole, and
VV-008's shoreline is no longer smeared (VV-012 shifts seams locally,
nothing visible). Sets whose DNGs carry no GainMaps (VV-024, VV-035,
VV-037) and all other sets render byte-identically. Cold times are
unchanged within noise (Slovenia 10.9-11.6 s vs PTGui 11.2 s, VV-017
9.9-10.1 s vs 12.0 s). Remaining gap: frame 9 of Slovenia carries veiling
glare (an additive, near-neutral offset: +0.006 in R, G and B over its
neighbours, saturation 0.30 vs 0.34) that the corrected shading now lifts
by the corner gain, so the upper-right tree line looks hazier than in
HEAD and PTGui. The fix is a per-image flare term in the default exposure
solve; our flare fit exists only inside the
opt-in EMoR solve. Cache tokens: `raw-color-v7`, `deghost:coherent-v4`
(and the passes/cylinder variants), render tiles v71, preview v54.

**Addendum (2026-12-11, alignment).** The maps broke `align` on VV-015: corner
gains of up to 4.7x, noise included, cost the detector the overlap matches that
linked two groups of frames. When the verified pairs do not connect every
image and a source carries GainMaps, path-based alignment (`align`, `stitch`)
runs once more on decodes without them (`retry_without_lens_shading`); control
points are pixel positions, so they hold for the shaded render. Connected sets
are untouched. Aligning every set unshaded was rejected: it changes cameras on
connected sets, with mixed effect (mean error: Slovenia 3.20 -> 1.74 px,
VV-004 8.92 -> 7.65, VV-017 5.77 -> 6.36). The pipeline's in-process
auto-align has no retry: it connects VV-015 as it is.

## ADR-0048 — Sensor-clipped samples carry no highlight headroom (2026-12-10)

**Context.** After ADR-0047, Slovenia's upper-right tree line showed a
milky veil with streaky "light shafts" that PTGui 12.27's reference does
not have. It was attributed to veiling glare lifted by the DNG GainMaps,
and five glare/shading corrections measured NO-GO. A probe
of the render stages found the actual cause in the automatic RAW display
view. `raw_capture_tone_references` turns on the highlight-headroom view
(`RawSdrDetail { preserve_highlights: true }`) when at least a quarter of
the frames have 5% of their 48x48 samples above white after exposure
gain. With the GainMaps, frames 5-9 qualified; frames 8 and 9 qualified
only through sensor-clipped sky (85 and 142 clipped samples) that the
corner gain had multiplied up to 3.06x white. Without the GainMaps no
frame qualified. The headroom view's backlight mask
(`color/local_contrast.rs`) darkens trees within about 320 px of the sky
and fades out below them; the un-darkened trees under that band read as
the veil. Rendering with the pointwise contrast view, or with the headroom
pass off, removed the streaks. The glare hypothesis did not hold up: in
the overlaps, frames 7, 8 and 9 agree on the scene-referred dark floor of
the tree tops. A per-frame glare fit on block dark quantiles gives
frame 9 about 1.7e-4 raw, which is negligible. Frame 9's gain there is
only 1.2-1.6x, so the veil is not in a corner.

**Decision.** A sample flagged in the source's sensor-clipping map no
longer counts as above white when the headroom vote is taken. The
shadow, median and highlight references still use every sample. The
clipping maps are passed to `view_transform_from_project` on every path
(final export, preview, detail viewer via `FinalArtifacts.sensor_clipping`)
so all of them pick the same view. `SensorClipping::from_mask` builds a map
without a RAW decode (tests).

**Consequences.** Slovenia drops to 3 of 14 qualifying frames (4 needed)
and renders without the headroom pass. The tree line is even with no
veil or band, the river is unchanged, and the upper-left sky is slightly
paler but keeps its blue and clouds. Cold export median 10.68 s
(10.53-10.92 after the fresh-binary warm-up run) vs PTGui 12.27 median
11.14 s (10.76-11.18; 5 alternating runs on a quiet machine). The other
seven RAW scorecard sets (Malaga, VV-004, VV-015, VV-017, VV-024, VV-035,
VV-037) render byte-identically. VV-017 keeps its headroom view on
unclipped highlights. Non-RAW sources have no clipping map, so nothing
changes for them. Shadows on Slovenia stay lighter than PTGui's overall,
which is the RAW development difference ADR-0012 already records, not a
veil. Cache tokens: render tiles v72, preview v55.

## ADR-0049 — Global refinement, overlap-guided pairs, unshaded matching (2026-12-11)

**Context.** The align benchmark (`docs/review/tools/align_bench.py`) against PTGui 12.27 found three geometry gaps behind the cross residuals.
The V1 solver chains per-pair Kabsch rotations along a spanning tree, so
redundant pairs and loop closures never shape the solution. The shared focal
stays on the sweep grid, with no distortion solve. Multi-row captures verify
far fewer pairs than PTGui (Slovenia 16 of PTGui's 91 links, VV-012 18 of
62), because the overlapping pairs lose the blind nearest-neighbour
descriptor race. VV-015 also needed a second full match pass without the DNG
GainMaps (ADR-0047) before it connected, and took 61 s to align.

**Decision.** Three alignment changes, plus parallel stages:

1. *Global refinement* (`alignment/refine.rs`, `refine_solution`). After the
   focal sweep, a Levenberg–Marquardt solve refines every rotation, the
   shared focal and radial `k1`/`k2` jointly on all observations. It uses
   symmetric pixel transfer residuals, Huber IRLS at 3 px, zero-mean priors
   on the radial terms in corner-relative units (σ 0.05) and a log-focal
   prior at the sweep's focal (σ 0.1). Without that prior the focal slid
   17–19% along a near-flat valley on the tele sets (VV-035, VV-037); σ 0.05
   and 0.2 measured within noise of 0.1. Radial terms follow the data: none
   under 30 observations, and `k1` alone for one or two pairs or under 150
   observations. Of the allowed orders, the fewest whose mean error is within
   3% of the best is kept: on the synthetic rolling-shutter set a `k2` that
   bought 0.9% absorbed readout skew and flipped the framing from
   rectilinear to spherical. The result is discarded if the mean transfer
   error grows by more than 10%. Solved poses carry a `PinholeRadtan` lens
   when distortion was fitted. The render, the persisted camera solution and
   `export-ptgui` (fitted PTGui a/b/c, within 3 px over the frame) honour
   it. Both the core `InitialPlacement` (`global_refine`, default on) and
   the project pipeline's focal-sweep re-solve run it, so a render-time
   re-solve lands where `align` did. The pipeline respects k1/k2 lens locks
   and skips calibrated lenses and fixed images; its BA cache key is now
   `ba:lm-v4`.
2. *Overlap-guided pair expansion* (`alignment/expand.rs`,
   `AlignmentPipelineConfig::pair_expansion`, default on, core pipeline
   only). When the first solve's mean error is under 30 px, every unverified
   pair whose predicted overlap is at least 15% both ways is matched again.
   The descriptor search is restricted to 2.5% of the image diagonal around
   each predicted position (`recovery::guided_rematch`). The pairs are
   verified through the standard RANSAC and acceptance gates, and the poses
   are re-solved. The expanded solution is discarded if it would push a
   passing set over the 10 px success gate. The solver's own mean error
   rises with the added pairs (VV-012 5.0 → 8.2 px, Slovenia 1.7 → 2.4),
   because handheld parallax makes them disagree; every pair added there is
   one PTGui links too, and cross still improves.
3. *Unshaded matching decodes.* `align_paths` always decodes RAW sources
   without the DNG GainMaps for feature matching. Control points are pixel
   positions, so they hold for the shaded render. This supersedes ADR-0047's
   retry (`retry_without_lens_shading` and `AlignmentSource` are removed).
   ADR-0047 had rejected unshaded matching for connected sets on mixed mean
   errors. With refinement and expansion the connected RAW sets now align at
   least as well as before on PTGui's points (cross: Slovenia 20.0 → 15.2,
   VV-004 33.5 → 28.1, VV-017 16.6 → 15.5). The desktop and pipeline paths
   decode their own images and are unchanged.
4. *Parallel stages*, all bit-identical to the serial code: decode,
   detection, previews, matching, bridge and patch recovery, and v2 content
   hashing in `align`. `alignment/fast_resize.rs` is a parallel replica of
   the image crate's Lanczos3/Triangle resize. The DNG rectilinear warp is
   hoisted, and RAW sizes are read from metadata only. Contrast recovery no
   longer re-matches pairs it could not replace.

**Consequences.** Measured on the 15 scorecard sets (`align
--level-from-lines`, release, AC power, one run after a warm-up pass). Pose Δ
is the per-image angle to PTGui's solution; cross is the median residual of
our solution on PTGui's control points. PTGui load + Align Images times are
from the benchmark (battery) and were not re-timed.

| Set | Pairs | Own mean px | Cross median px | PTGui own | Pose Δ mean/max ° | Focal Δ | Wall s | PTGui s |
|---|---|---|---|---|---|---|---|---|
| Boat | 7 → 7 | 0.63 → 0.59 | 0.9 → 0.8 | 0.77 | 0.3/0.4 → 0.2/0.3 | +0.1% → +0.7% | 0.23 | 1.97 |
| Brava | 3 → 3 | 1.62 → 1.41 | 4.1 → 3.5 | 2.90 | 0.9/1.3 → 0.4/0.6 | +7.4% → +3.3% | 0.68 | 2.03 |
| Dachterasse | 22 → 48 | 3.57 → 2.51 | 13.8 → 8.4 | 9.68 | 1.1/2.1 → 2.6/4.2 | −1.5% → −7.6% | 1.25 | 2.87 |
| Malaga | 1 → 1 | 3.38 → 4.29 | 8.1 → 7.7 | 5.08 | 0.3/0.3 → 0.3/0.3 | +4.1% → +3.2% | 0.42 | 1.98 |
| Slovenia | 16 → 45 | 2.14 → 1.86 | 20.0 → 15.2 | 5.31 | 0.8/1.4 → 0.4/0.5 | −0.6% → +0.3% | 3.05 | 4.69 |
| VV-004 | 57 → 240 | 6.79 → 2.48 | 33.5 → 28.1 | 19.14 | 2.4/4.7 → 1.0/3.8 | +20.4% → +17.8% | 5.60 | 8.88 |
| VV-006 | 12 → 15 | 2.46 → 2.58 | 8.0 → 5.9 | 2.65 | 0.4/0.6 → 0.1/0.2 | +2.3% → −0.1% | 1.28 | 2.30 |
| VV-008 | 13 → 15 | 3.49 → 3.17 | 9.1 → 5.9 | 2.69 | 1.9/2.9 → 0.3/0.4 | +8.5% → +0.9% | 1.65 | 2.42 |
| VV-012 | 18 → 49 | 4.05 → 6.21 | 21.0 → 19.1 | 10.83 | 1.7/3.5 → 0.8/1.3 | −6.7% → −1.9% | 3.05 | 3.18 |
| VV-013 | 5 → 5 | 2.18 → 2.18 | 21.4 → 17.5 | 8.52 | 2.8/5.5 → 2.9/5.7 | −20.6% → −20.1% | 0.94 | 2.13 |
| VV-015 | 12 → 12 | 3.12 → 2.52 | 25.7 → 19.3 | 5.04 | 7.0/15.7 → 6.8/15.3 | −1.2% → −0.7% | 7.10 | 3.19 |
| VV-017 | 27 → 81 | 4.28 → 4.32 | 16.6 → 15.5 | 4.66 | 0.6/1.3 → 0.5/0.7 | −0.0% → +0.6% | 3.14 | 4.40 |
| VV-024 | 23 → 42 | 2.01 → 1.73 | 6.1 → 3.4 | 2.16 | 0.7/1.1 → 0.7/1.1 | +3.5% → −6.8% | 2.86 | 4.02 |
| VV-035 | 12 → 12 | 2.02 → 1.64 | 3.1 → 2.7 | 1.60 | 0.5/0.7 → 0.3/0.4 | +1.7% → +0.6% | 1.14 | 2.74 |
| VV-037 | 6 → 6 | 2.07 → 1.76 | 8.1 → 6.2 | 2.67 | 0.6/0.9 → 0.6/1.0 | −7.8% → −7.9% | 0.72 | 2.45 |

- Speed: every set but VV-015 aligns faster than PTGui's load + Align
  Images (VV-012 by the narrowest margin, 3.05 vs 3.18 s). VV-015 went from
  61.5 s (two match passes) to 7.1 s against PTGui's 3.2 s. About 1.4 s of
  that is the first pass, 3.5 s contrast recovery (a second detection on
  the linear sources plus the matching it feeds) and 1.5 s patch recovery,
  where `patch_ties`' dense NCC search (an f32 GEMM) dominates. This stays
  open.
- Every set solves without help, and VV-015 connects on the first pass with
  the same 294 control points as the old retry. Cross improves on every
  set. Malaga (one pair, 54 points) loses 0.9 px of its own mean error.
  VV-012's own mean rises with the parallax-inconsistent pairs that PTGui
  also links.
- The cross residual cannot reach zero on the handheld multi-row
  sets by construction. Refined on PTGui's control points alone, our model
  fits them about as well as PTGui does (Slovenia 6.0 vs 5.3 px, VV-017 6.4
  vs 4.7, VV-012 10.2 vs 10.8), but then misses our own points by 14–15 px.
  Fitted on both sets, it fits ours and misses PTGui's. The two point sets
  disagree with each other (parallax), so on these sets neither
  application's cross figure is a ground-truth error.
- Dachterasse's poses move away from PTGui's (mean 1.1° → 2.6°) while
  fitting PTGui's own points better (cross 13.8 → 8.4 px). Its focal, like
  VV-024's and VV-037's, sits 7–8% from PTGui's along a flat valley the
  points do not resolve.
- Pixels: real-photo baselines regenerated after review (framing size
  changes of 0–2% from the refined focal; the content is unchanged in
  review): `real-boat`, `real-boat-fullres`, `real-boat-orb-perturbed`,
  `real-newspaper`, `real-prague`, `synthetic-photo-parallax`,
  `synthetic-photo-rolling-shutter`, `synthetic-photo-multirow`,
  `synthetic-photo-multirow-2x4`. Gate reprojection on cold caches: boat
  0.81 px, boat-fullres 1.71, perturbed 1.34, newspaper 1.05, prague 2.42.
  New hard-capture dataset `real-multirow-handheld` (Slovenia, 14 developed
  1024 px frames). It gates a 70-pair floor (37 verified pairs before, 89
  now) at 1.58 px, in the every-push and weekly CI jobs.
- A warm `.panobella-cache` in the quality-lab artifacts dir served the old
  BA during baseline regeneration. The `ba:lm-v4` bump invalidates such
  entries, and the baselines above were regenerated cold.
- Measured NO-GOs: sRGB-encoded detection luma
  for float inputs (VV-004 crosses the 10 px gate at 12.3 px), a 5% expansion
  radius (no change), and 4000/8000 keypoints for VV-015 (no new cross-row
  pairs).
- 2026-12-25 addendum (`ba:lm-v5`): the refinement runs on the observations the
  sweep was solved on. After an ADR-0009 rescue it used the uncleaned set, whose
  error could not beat the cleaned sweep's, so rescued sets silently kept the
  sweep's focal and no distortion. Images appended to a fixed prefix now
  inherit its distortion when they share lens group and size.
- 2026-12-27 addendum (`ba:lm-v6`): the project pipeline's sweep also has to beat
  the solve at the hinted focal (ADR-0012), and neither sweep's rescue may drop
  an image's last connection. Rigs without viewpoint images chain their stations
  before the averaging, which now runs until it settles; three rounds from the
  identity left a station up to 51 degrees off.

## ADR-0050 — Spread-keypoint retry for scenes with one busy region (2026-12-25)

**Context.** `align` verified no pair of Waves-CoastSun-01, six overlapping
frames of a coast with sun glitter on the water. The detector keeps the 2000
strongest corners of the whole frame. Glitter specks are the strongest corners
in the picture and differ in every frame. In five of the six frames nearly all
keypoints lay in the glitter patch, and the houses, trees and shoreline got
almost none.

**Decision.** When the match graph is still disconnected after bridge, contrast
and patch recovery, `AlignmentPipeline` detects once more with
`KeypointSelection::SpatiallyEven` and matches the unverified pairs through the
unchanged gates. The selection (`features::keep_spatially_even`) takes the
strongest corner of every grid cell, then every second strongest, and so on,
both at the per-level cap and at the final cap. The grid has 16 cells along the
longer side, and the pass keeps at least 4000 keypoints. Ties break by
position, so it is deterministic. Sets of up to 16 frames without metadata
placement check every pair, others the candidate pairs. Linear (RAW) sources
use the contrast-recovery luma.

**Measured.**

- CoastSun: 0 → 15 verified pairs of 15, 1220 control points, 5.4 px. The focal
  is 2755 px (72.8° wide), which fits the Galaxy S23 main camera. Grids of 8 to
  64 cells with 2000 to 8000 keypoints all connect the set, with focals within
  2708–2806 px. A larger budget without the spread does not: the 16000
  strongest keypoints verify 7 pairs and leave the graph disconnected.
- Forced as the first pass (16 cells, 4000 keypoints) on six corpus sets, it
  raises the mean error on Slovenia (2.4 → 5.3 px), Alicante (3.3 → 4.9),
  RockyCove (3.1 → 4.2), Dachterasse (3.9 → 6.1) and VV-015 (4.0 → 6.4), and
  lowers it slightly on VV-012 (8.2 → 7.8). With 2000 keypoints the first-pass
  graph of Dachterasse falls apart. So it stays a retry.

**Consequences.** It runs last, so a set that any earlier step connects keeps
its exact result and speed. A set that cannot be connected pays one more
detection and matching pass before it fails. Regression tests:
`pipeline_aligns_a_scene_whose_strongest_corners_are_glitter`,
`glitter_retry_does_not_connect_unrelated_scenes`, and the corpus case
Waves-CoastSun-01.

## ADR-0051 — Colour evidence in the automatic motion analysis (2026-12-25)

**Context.** The coherent deghost step marked motion only where the smoothed
luma of the covering sources differs by 0.13. In VV-004 a brown dog on dark
sand differs by 0.05–0.10, so only part of its positions was found and a seam
left a second pair of hindquarters. PTGui and Lightroom show one dog.

**Decision.** (1) Cells whose smoothed hue differs by `CHROMA_SPREAD` (0.15)
between sources count as motion too. Hue is a ratio of the square-root RGB
channels, so exposure and vignetting residuals cancel. (2) The regions are
solved twice, from luma alone and from luma plus colour. A region of the wider
solve is used only if colour grows its evidence by at least a quarter
(`MIN_COLOR_GAIN`) and every subject the luma solve kept in one source still
comes from one source; otherwise the luma outcome stands. (3) Sets with
capture passes keep their own evidence and are unchanged.

**Measured** (20 corpus sets with automatic deghosting). VV-004 shows one
whole dog; VV-008's shoreline and a cloud in VV-012 are no longer pieced
together from two frames; the other sets are pixel-identical. Without rule (2)
VV-012 lost its dog's head and Dachterasse's furniture broke up; without the
growth limit 45 extra cells on 3404 reshuffled VV-017's crowd and left stray
heads. Regions that colour repairs grow by 60 % or more.

## ADR-0052 — The blend reads only what it weights (2026-12-25)

**Context.** The warp sampled every image at every pixel it covers, and the
multiband blend built every image's Laplacian over the whole work tile. Beside
a seam map most of that is multiplied by zero: VV-004 has about twelve images
per pixel and spent half its render CPU on sampling. Each expansion step also
blurred the enlarged level, the largest single cost on small sets.

**Decision.**
1. `render::seam_reach::SeamReach` marks, per 32 px canvas cell, the images
   whose seam label lies within the blend's reach: the 8 px transition, the
   softening radius of the blend mode and the pyramid filters
   (`multiband_reach`, `5 * 2^(levels-1)`). The warp skips the others. The map
   stands down for every mode that reads plates without a weight: exposure
   fusion, the gradient corrector, the capture-pass shadow floor, green masks
   and feather softening.
2. `pyramid::RgbExpansion` evaluates bilinear expansion plus 5x5 Gaussian
   directly on the coarse level, row by row. Clamping the coarse index equals
   clamping both steps, so there is no border path. The Laplacian exists one
   row at a time, only where the image has weight.
3. The pyramid and its accumulators use single precision.
4. The RAW view's box blurs scan four rows at once and skip the coverage blur
   of windows without gaps (exactly one).

**Measured.** (1), (4): byte-identical on nine and two corpus sets. (2), (3):
at most one code value of 255, in about one sample per million. Output bytes
still do not depend on the tile size (512 against the default on five sets).
Cold exports, medians of three before and after: VV-004 14.2 to 8.2 s,
Waves-RockyCove-01 16.2 to 12.1 s, VV-017 10.7 to 9.1 s, Slovenia 9.0 to
7.5 s, VV-037 3.6 to 2.8 s; all 23 sets 128 to 99 s against PTGui 12.27's
169 s. The closest set, VV-017, takes 81 % of PTGui's time.

**Rejected.** mimalloc instead of the system allocator: same wall time.

## ADR-0053 — Faster alignment with the same solutions (2026-12-25)

**Context.** VV-015 was the one corpus set PTGui 12.27 loaded and aligned
faster (3.2 s, measured 2026-12-11, against 6.5 s). Its graph only connects
after the contrast and patch recovery passes; brute-force descriptor matching
took 40 % of the CPU and the dense patch correlation 23 %.

**Decision.** Same results, less work:
1. 256-bit descriptors are matched in one pass that serves both directions
   (`matching::nearest_packed`); other descriptors keep the generic search.
2. The patch search (`patch_recovery::best_targets`) bounds every correlation
   with 44 cosine coefficients plus the norm of the rest (Cauchy-Schwarz) and
   computes only those that can win. The winner's score no longer depends on
   the matrix kernel the CPU selects. The subpixel window shares its
   horizontal interpolation between shifts.
3. Patch pairs run in order and stop once an earlier acceptance has joined
   their groups (`evaluate_bridges`).
4. ORB describes only keypoints that can survive the global limit; FAST,
   Harris, orientation and BRIEF run on rows and integers.
5. The resize runs both passes per output row, without a full intermediate
   image. Sets of up to 16 images keep their detection-size images for the
   contrast pass.
6. The RAW camera matrix is applied in place and in parallel, the DNG warp
   computes its positions a row at a time, and the horizon and line searches
   run per view in parallel.

**Measured.** Project and report files are identical to the previous build on
all 23 corpus sets (timings aside). Cold `align`, medians of three alternating
runs: VV-015 6.5 to 2.6 s, VV-004 4.0 to 3.1 s, all sets 38.7 to 25.3 s.

**Rejected.** A planar descriptor layout (16 descriptors per block): the
compiler does not vectorise it, about 6x slower than comparing byte by byte.

## ADR-0054 — Area-averaged exposure sampling on a cell-centred grid (2026-12-26)

**Context.** The exposure solve compared single pixels on a power-of-two grid.
A point sample on texture turns noise, a few pixels of misregistration or a
difference in sharpness into a brightness difference; the vignetting fit had
the same problem and has averaged a small window since ADR-0041.

**Decision.**
1. `photometric/sampling.rs` divides the frame into square cells, one per
   point the caller can afford, and samples the pixel at each cell's centre.
2. The exposure solve compares the mean linear colour of the vignetting fit's
   5x5 window (about 16 px on a 4000 px frame) and tests saturation on the
   window's peak. The per-pair cap rises from 2000 to 4000 samples, and pairs
   run in parallel.

**Measured** on the 23 corpus sets, six grid positions each, against a 16x
denser area-averaged solve: mean gain error 0.0102 EV before, 0.0091 EV with
the new grid alone, 0.0018 EV with this decision. With a known ratio of 0.70
between a sharp and a soft frame, point samples return 1.18
(`a_difference_in_sharpness_is_not_mistaken_for_exposure`). In the finished
panoramas (`seam_metric.py`, six corpus sets) the brightness
mismatch along seams is lower than in the PTGui references on all six and the
step at the seam lower on five; against our previous renders the two are about
even, since both errors are below what shows. Render times are unchanged.

**Rejected.** Fitting the grid to the overlap instead of thinning the points
that land in it: no measurable gain.

**Also.** The automatic framing dropped every frame more than 180 degrees from
the left edge of the panorama (`window_offset` in `panorama.rs`); the new
`real-lookout` set showed it.

**Known limit.** A gain below one turned clipped white into grey; solved by
ADR-0056.

## ADR-0055 — Vite+, pnpm and React 19 for the desktop frontend (2026-12-26)

**Context.** The frontend used npm, Vite, Vitest, ESLint and `tsc` side by
side, with no formatter, and React 18.

**Decision.** Vite+ (`vp`) runs dev server, build, tests, formatter (oxfmt) and
type-aware linter (oxlint) from one `vite.config.ts`. pnpm 12 and Node 26
replace npm and Node 20. React 19 runs with the React Compiler, TypeScript is
at 7. CI runs `pnpm run check`, `pnpm test` and the build.

**Consequences.**
- The compiler skips work when an object is the same as before. State from the
  backend must arrive as a new object; test doubles must not change and return
  the same one.
- Test files that need their mocks first keep the harness import in its own
  group at the top, so the import sorter leaves it there.
- The formatter skips the fixtures the Rust generators write.
- Accessibility findings are warnings for now; errors fail CI.

## ADR-0056 — Clipped white stays white under gains below one (2026-12-26)

**Context.** Every stage multiplied samples by the exposure and white balance
gain, clipped or not. A blown sky at gain 0.6 became a grey patch beside the
white of the next frame, vignetting correction drew a halo into it, and
deghosting took the difference for motion.

**Decision.** `photometric/clip.rs` applies all per-image gains. Samples of
integer sources fade from their gain toward the panorama's white (the largest
gain of the set per channel, at most one) as their darkest channel, read before
vignetting correction, nears the clip level. The fade is in linear light,
starts no lower than 0.5, and its width follows the gain (average slope 2).
Float sources keep the plain gain (ADR-0046). WGSL and GLSL mirror it.
Deghosting keeps the plain gains and treats a clipped sample as a range up to
the brightest frame; one with a clipped channel has no hue there. What
vignetting correction adds above white fades out toward the clip level too, so a
blown sky has no brighter corners.

**Measured.** Of 23 corpus sets, 16 are byte-identical and seven change only in
highlights. In `real-library` and `real-lookout` the grey sky is gone. Render
time is unchanged.

**Rejected.** Fading to 1.0 always (changes sets with one common gain); a luma
or brightest-channel criterion (colored objects turn white); a fixed fade
width; faded values in deghosting (a clipped frame then contradicts one that
resolves the sky).

**Known limits.** Where one frame clips and its neighbour resolves the sky just
below white, a faint step remains. Strong brackets blended without seams or
fusion get brighter midtones. EMoR baking applies its own gains.

## ADR-0057 — Min-cut seams go around objects (2026-12-26)

**Context.** The min-cut refine (band 8 for new projects, ADR-0045) was no
better than no refine: 74.8k px of clearly visible seam over 22 corpus sets
against 73.0k. Signed averaging hid objects that one frame shows, a seam at the
rim of the band was free, only 64 pairs were refined, and the frame centre
outweighed the content.

**Decision.** An edge costs seam length plus the mean absolute difference in
square-root RGB (weighted 0.3, 0.55, 0.15; luma alone until 2026-12-27) after
removing the pair's median offset per channel; 0.01 costs one pixel.
Rim edges count, every pair is refined, and passes on cells of 16 and 8 solve
pixels come first. The frame-centre weight is 0.4 inside the min-cut.

**Measured.** 34.7k px of clearly visible seam (RMS above 0.12 in 15x15 px
windows of the full-resolution frames, a measure the solver does not use), at
the render time of the old refine. Band 0 is byte-identical. The constants were
chosen on the same sets.

**Rejected.** Band 16 (slower, no gain); frame-centre weight 0 (pulls seams to
the frame edges); correcting only the weights (much smaller gain).

**Known losses.** A thin mast with parallax (`dachterasse`) and a palm trunk in
VV-017 (both whole again since ADR-0061), and a tree crown in VV-015 beside a frame that shows only sky there.

## ADR-0058 — Project folders are untrusted (2026-12-26)

A project's `adapters.json` can only add requirements (a tool version, no
unverified tools). Programs, arguments and the permission for unverified tools
come from the user's file. Project hooks have their own switch, off by default
and not settable by managed defaults.

**Rejected.** Asking for approval per project: the user's file already is that
approval.

## ADR-0059 — Joint refinement in the fixed-pose calibration (2026-12-26)

The fixed-pose calibration fit searched focal length and `k1`/`k2` in turn and
stopped in the valley where they trade off. The accurate preset now ends with a
Levenberg-Marquardt refinement of all three on the same residuals and accepts
only steps that lower the same objective. All 18 cases of `calibration_sweep`
reach the true lens. The calibration sets are held against the generator's
lens, not against a recorded fit.

## ADR-0060 — No motion regions from two views (2026-12-26)

**Context.** Automatic deghosting ignores places that only two frames see
(`MIN_VIEWS = 3`). Capture passes are the exception: they compare two passes.

**Decision.** Keep it. The min-cut seam (ADR-0057) handles two-frame overlaps.

**Measured** on the 20 corpus sets with deghosting. Two-view seeds on the
existing grid change two sets visibly, both parallax without a moving subject;
one gets worse. A grid twice as fine changes 13 of 19 sets, adds about 1.3k px
of clearly visible seam to 35k, and replaces the half passer-by in VV-017 with
another cut person.

**Why.** With two views parallax and motion look alike, and a forced owner puts
a step at the border of the region.

## ADR-0061 — Frames are aligned along the seams (2026-12-27)

**Context.** The cameras are pure rotations, so where near and far objects
share an overlap, a seam across the one that does not line up shows a step.

**Decision.** After the seams are final, `render/seam_align.rs` finds the shift
between the two frames along each seam (dynamic programming; matching along the
seam after Jia and Tang, "Image Stitching Using Structure Deformation", TPAMI
2008) and bends both frames by half of it, fading out over 4 % of a frame's
long side. A stretch keeps its bend only if it also helps beside the seam,
where the search did not look; places there that a frame does not cover do not
count, and half of them must be covered. Toward an end of the seam where a
shift lines nothing up it fades out: carried on to there, it bent a straight
wall in VV-017. On for new projects; absent = off, with the same
bytes and cache keys as before.

**Measured** on the 20 corpus sets with seams: places where an edge breaks at a
seam fell from 84 to 58 (29 fixed, 3 new, none of those visible by eye) for
1.6 % more CPU time. In `real-library`, which was not used for tuning, a cut
poster text, a kerb and a lane line are whole.

**Rejected.** Moving only the frame that loses the seam (twice the strain); a
stricter keep limit (loses the fixes in VV-017); higher shift prices (loses
those in VV-015).

**Known limits.** Steps beyond 48 units (1/4000 of a frame's long side each)
stay. Thin straight objects near a seam can bend slightly. The GPU warp hands
over to the CPU when a bend exists.

## ADR-0062 — AGPL-3.0-or-later instead of GPL-3.0-or-later (2026-12-27)

**Decision.** The project moves from GPL-3.0-or-later to AGPL-3.0-or-later,
before its first release and before anyone else has contributed.

**Why.** A hosted version may come one day. Under the GPL someone could run a
changed version as a service and keep the changes; section 13 of the AGPL asks
them to offer the source to its users.

**Dependencies.** All can be combined with it: `rawloader` (LGPL-2.1, whose
section 3 allows GPL-3.0) and the optional `jpegxl-rs` (GPL-3.0-or-later) through
section 13 of the GPL and the AGPL, MPL-2.0 crates through its secondary licences,
and the IJG terms of `jpeg-encoder` only ask for a credit.

**Consequences.** The exported web viewer carries a licence notice and a link to
the source, because every page made with it passes its code on. The engine's
daemon needs nothing in the code: section 13 binds those who change the program.

## ADR-0063 — A solution covers the included photos (2026-12-27)

**Context.** A stored camera solution had to have a pose for every photo, and
`project_enabled_only` dropped it as soon as one photo was left out. Each
preview and export of such a project solved it again.

**Decision.** A solution is current when every included photo has a pose, no
pose names an unknown photo, and the inputs hash matches
(`camera_solution_is_current`). The hash is computed over the whole project as
before and does not contain `enabled`, so no saved project changes its hash.
`project_enabled_only` checks the whole project, then gives the smaller one the
poses under their new ids and its own hash. Leaving out a placed photo and
taking it back therefore keeps the positions; including a photo without a pose
makes them old. Align and Optimize solve again when the stored poses are not
exactly those of the included photos.

Two things follow the ids along: painted seams get an id map
(`SeamConstraintsV1::image_map`), and the digest of a left-out photo survives a
missing file.

**Protected by** projects saved before the change
(`saved_projects_stay_aligned.rs`, `keep_matched_points.rs`): same hash, same
poses, same framing, no solve.

**Rejected.** Hashing only the included photos: every saved project with a
left-out photo would have needed a new `InputsHashRevision`, and leaving one
out would have made the solution old.

## ADR-0064 — The desktop keeps matched points (2026-12-27)

**Context.** The desktop's align job stored cameras but not the points they
came from. Nothing could show or edit them, and each preview with a cold cache
matched all photos again.

**Decision.** The job matches by itself (`auto_align.rs`) and stores the points
as `auto_<n>`, as `align` does on the command line; the solve then runs on the
project's points. A photo counts as matched before when it has an automatic
point, or a pose in a project with points. A pair of two such photos is not
matched again, in the first pass, the recovery passes or the expansion, so a
removed point does not return. `fresh` drops the `auto_<n>` points and nothing
else.

Renders without points still match by themselves, and rigs, stereo, sequences,
merged brackets and dual-fisheye imports keep their own path.

**Measured** on `real-boat`: the error from the stored points is within 0.2 px
of the one the automatic solve reports.

## ADR-0065 — Brightness and color are evened out along the seams (2026-12-28)

**Context.** Clear skies showed steps or soft bands between photos. The frames
differ there by 5 to 10 levels (mean) after gain and vignetting. Fitting the
gains again, or a free radial falloff, takes away less than a tenth of it, up to
a fifth in one set (VV-037). In developed photos the sky differs one way and the
ground the other: the tone differs per photo, and one gain and one radial curve
cannot follow it.

**Decision.** After the seams are final, `render/seam_level.rs` solves for one
smooth gain field per frame and color channel on cells of 32 units (1/4000 of a
frame's long side each). At a seam the fields of both frames take up the
difference between them, away from it they fade out over about 800 units.
Smooth cells decide. Textured cells hold 15 times less, clipped cells and cells
that differ too much (moving things) have no say, and white stays white. The
fields depend on canvas, labels and frames only, so tiles do not matter. On for
new projects (`photometric.seam_level`); absent = off, with the same bytes and
cache keys as before.

**Measured** with `docs/review/tools/sky_steps.py` (step left between boxes on
both sides of a seam in smooth places, slope taken off, 8-bit levels):

| Set | brightness, median (90 %) | red minus blue, median (90 %) |
|---|---|---|
| Boat | 4.0 (12.3) -> 1.4 (2.1) | 0.9 (4.4) -> 1.0 (2.4) |
| VV-013 | 4.0 (4.5) -> 0.5 (0.7) | 5.0 (5.6) -> 0.2 (0.6) |
| VV-006 | 1.5 (6.5) -> 0.3 (0.9) | 4.3 (7.0) -> 0.5 (1.4) |
| Brava | 1.8 (3.3) -> 0.6 (1.4) | 5.3 (8.4) -> 0.6 (1.4) |
| VV-012 | 1.3 (3.1) -> 0.7 (3.3) | 9.8 (20.2) -> 2.1 (10.6) |
| VV-024 | 2.0 (2.7) -> 0.1 (0.4) | 0.9 (2.9) -> 0.5 (1.6) |
| VV-035 | 4.4 (9.3) -> 1.1 (3.6) | 4.4 (8.6) -> 1.1 (4.7) |
| Waves-RockyCove-01 | 5.0 (7.6) -> 0.2 (0.5) | 3.8 (7.8) -> 0.3 (1.0) |

The same measure away from the seams, the sky's own variation, has medians of 0.2
to 1.7 levels.

The corpus sets were compared by eye: none got worse. About
3 % more CPU time.

**Rejected.** Holding the difference at the seam more firmly (about three times: the
same picture). A wider blend: it also mixes what does not line up.

**Known limits.** It stands down with exposure fusion, local warp, parallax
planes, the gradient blend and capture passes with highlight offsets of their
own (ADR-0046). Clouds that moved between the shots still show a soft border.
Layer exports are not evened out.

## ADR-0066 — The project is called Panobella (2026-12-28)

**Context.** The project was called AuraStitch until 2026-12-28. The name is too
close to AutoStitch, a well-known panorama stitcher. Nothing had been released.

**Decision.** Everything is renamed to Panobella: crates, programs, packages,
bundle identifier, settings folder, environment variables and file endings.

Still read, so the owner's earlier work opens:

- project files `.aurastitch.json`, `.aurastitch` and `.aurastitch-project`, and
  batch lists `.aurastitch-batch`; saving keeps a file's own name;
- preferences, `lens_db.json` and `camera_sensor_db.json` from the old settings
  folder `dev.aurastitch.AuraStitch`, copied by the first program that needs the
  settings folder while the new one does not exist; the old folder stays;
- the theme in the frontend's storage under `aurastitch.theme`;
- cache folders whose marker names `aurastitch`.

Kept under the old name, because they are stored values: the batch job and group
keys, the schema identifiers of crash records, deep-zoom manifests, the corpus
manifest and local benchmark files, and the lens profile source `aura_exchange`.
The camera solution's inputs hash and the content hashes never held the name.

New projects are saved from the app as `.panobella`, because an operating system
ties only the last ending of a file name to a program and `.panobella.json` would
belong to every JSON editor. `.panobella.json` stays a valid name; the command
line tool still writes it.
