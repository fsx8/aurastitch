# AuraStitch agent notes

AuraStitch is a panorama stitcher written in Rust, with a command-line tool and
a desktop app.

- `DECISIONS.md`: decision log. Read ADR-0001 to ADR-0005 before touching
  alignment or the pipeline.
- `improvement_backlog.md`: open work. `epics/`: briefs for larger unfinished
  work.
- `docs/release/RELEASING.md`: how a release is built and reaches Homebrew;
  the scripts and the tap's files are in `packaging/`.
- `docs/dev.md`: development setup, including optional data that is not in the
  repository.
- `local/` is gitignored: private notes and data that must not be committed.
  Nothing in the repository may need it to build or to pass its tests.

When writing about other stitchers (PTGui, Hugin, Lightroom): name them for
interop, benchmarks and measurements of their output. Say what our code does
and why, not that another program does the same, and never describe the
internals of a closed program.

## Workspace layout

- `crates/aurastitch-core/`: core stitching logic (CPU reference) + render pipeline, photometric, seam/blend, warp, deghost, lens, color. Bundle adjustment lives in `src/ba/`; its modules depend on each other in one direction, from `geometry` and `pair_obs` up to `v2_solver` (`lm.rs` is the joint polish).
- `crates/aurastitch-pipeline/`: cached pipeline orchestration (preview + final render), invalidation, checkpoints/resume. `lib.rs` holds the `Pipeline` type and cache version constants; stages live in `inputs.rs`, `alignment_stage.rs`, `photometric_stage.rs` (incl. seam), `preview.rs`, `final_render.rs`, keys in `cache_keys.rs`.
- `crates/aurastitch-project/`: project schema + helpers (migrations, templates, review/support bundle schemas). `lib.rs` only lists modules and re-exports: `project.rs` holds `AuraProjectV1`, each settings struct sits with its serde defaults in a module of its subject, and the methods are in `io.rs`, `validation.rs`, `camera_solution.rs`, `lens_binding.rs` and `response_curve.rs`.
- `crates/aurastitch-cache/`: on-disk cache store + stats/pruning.
- `crates/aurastitch-paths/`: type-level path-provenance policy (`ProvenancePath<P>` + `AutoDeletableMarker`) shared across crates; deleting user-picked/project paths is a compile error.
- `crates/aurastitch-storage/`: disk-backed tiled storage primitives (out-of-core): tile stores, `scratch` temp-file pool, `vchunk` virtual chunk descriptors.
- `crates/aurastitch-gpu/`: WGPU compute kernels (acceleration only; CPU remains reference).
- `crates/aurastitch-preview/`: preview scheduler (headless).
- `crates/aurastitch-engine/`: headless orchestration entrypoints (engine/daemon mode).
- `crates/aurastitch-batch/`: batch runner + queue integration.
- `crates/aurastitch-cli/`: CLI entry point + project/cache/batch/export utilities (includes web viewer assets). `args/` defines every command; `main.rs` only dispatches to `*_cmd.rs` modules (one per command family).
- `crates/aurastitch-tauri/`: React UI + Tauri v2 backend (`crates/aurastitch-tauri/src-tauri/`).
- `crates/aurastitch-plugins/`: plugin interfaces/registry hooks.
- `crates/aurastitch-diagnostics/`: diagnostic artifacts (reports, overlays, support bundles) + the shared redaction helpers (`src/redact.rs` — hook/crash/project redaction used by the support-bundle builders).
- `crates/aurastitch-roundtrip/`: external-editor handoff + layered round-trip helpers (backs the `handoff-reimport`/`export-layers`/`layers-bridge-photoshop` CLI commands; shared by CLI + desktop).
- `crates/aurastitch-metrics/`: metrics schemas/helpers (timings, perf reports).
- `crates/aurastitch-sdk/`: stable Rust SDK API for embedding/automation.
- `crates/aurastitch-cabi/`: C ABI wrapper around SDK/engine.
- `crates/aurastitch-py/`: Python bindings (maturin).
- `crates/aurastitch-tests/`: baseline-driven regression runner + datasets + baselines.
- `crates/aurastitch-wgpu-preview/`, `crates/aurastitch-wgpu-plugin/`: GPU preview + small GPU tools.

## Local development (Ubuntu 24.04 / arm64)

The full workspace includes the Tauri crate, which requires GLib/GTK/WebKitGTK system libs. Install with `./setup_env.sh`.

UI prerequisites:

- `crates/aurastitch-tauri/` uses React 19 (with the React Compiler) and Vite+ (`vp`), which runs dev server, build, tests, formatter and linter from `vite.config.ts`. It needs Node 26 (`.nvmrc`) and pnpm 12; install with `pnpm install`.

Python bindings:

- `crates/aurastitch-py/` builds with `maturin` (see `crates/aurastitch-py/README.md`).

## Git workflow

- One commit per finished piece of work, in the existing message style
  (`ui: …`, `core: …`, `docs: …`, `chore: …`), with formatting and the lints
  and tests of the crates it touches green.
- Run the full checks once per group of related commits, on the combined
  result and before it is pushed, not after each commit: workspace lints and
  tests, and the dataset, corpus and UI gates the group touches. If one fails,
  find the commit that caused it and fix that. Run a gate earlier only when the
  next step depends on its result, such as comparing renders while changing
  what they look like.
- Never push or rewrite published history unless the maintainer asks.
- Screenshot baselines, dataset baselines and golden fixtures belong in
  commits; local scratch files do not.
- If `local/AGENTS.md` exists, read it: it holds notes for this machine.

## Common commands

```bash
# Full workspace tests (includes Tauri crate)
cargo test --workspace

# Workspace tests without the UI crate
cargo test --workspace --exclude aurastitch-tauri

# Faster subset (core + CLI + baseline runner)
cargo test -p aurastitch-core -p aurastitch-cli -p aurastitch-tests

# Scoped edit loop (measured 2026-12-11 on M1: core --lib check ~1.8s warm,
# --all-targets ~6x that, --workspace multiplies again; dev debuginfo is
# line-tables-only per the workspace [profile.dev], which cut warm core
# builds 16.4s -> 2.8s). Aliases live in .cargo/config.toml:
cargo check-core      # check -p aurastitch-core --lib
cargo check-cli       # check -p aurastitch-cli
cargo clippy-core     # clippy -p aurastitch-core --lib -- -D warnings
cargo test-core       # test -p aurastitch-core --lib
# Parallel test execution (installed locally; CI uses it too):
cargo nextest run -p aurastitch-core --lib
# Cold/feature-variant builds benefit from sccache when configured
# (RUSTC_WRAPPER=sccache); warm incremental dev checks pass through it.
# The slow image tests run about ten times faster lightly optimised, which is
# how CI runs them (.github/ci-tests.toml; debug assertions stay on):
.github/scripts/test-shard.sh crates   # all but the desktop crate; or one shard
# A branch without a pull request is only checked by hand:
gh workflow run ci.yml --ref <branch> -f scope=linux   # or all, windows, weekly

# Baseline runner / datasets
cargo run -p aurastitch-tests
AURASTITCH_RUN_DATASETS=1 cargo test -p aurastitch-tests
cargo run -p aurastitch-tests -- --dataset <dataset>
cargo run -p aurastitch-tests -- --update-baseline

# UI (from crates/aurastitch-tauri/)
pnpm install
pnpm test
pnpm run check   # format, lint and types; `pnpm run format` fixes the format
pnpm tauri dev
# or for UI debugging:
pnpm run browser:dev

# GPU kernels + GPU-accelerated render path (optional; requires a working WGPU adapter)
cargo test -p aurastitch-gpu --features wgpu
cargo test -p aurastitch-core --features gpu
cargo test -p aurastitch-cli --features gpu

# Real-image alignment works in ALL builds via the pure-Rust ORB detector
# (`alignment/features_orb.rs`, `--detector orb_rust`, the `align` default;
# the only real detector — the orb/akaze/sift names are deterministic grid
# fixtures). Its correspondences feed the real bundle-adjustment solver (`ba/`).
# See DECISIONS.md ADR-0001..0005, ADR-0034.
cargo build -p aurastitch-cli --release
./target/release/aurastitch-cli align -i crates/aurastitch-tests/datasets/real-boat/*.jpg -o /tmp/boat.json
./target/release/aurastitch-cli export --project /tmp/boat.json --out /tmp/boat.png --format png
# One-shot alternative (align + auto-frame + export):
./target/release/aurastitch-cli stitch -i crates/aurastitch-tests/datasets/real-boat/*.jpg --out /tmp/boat.png
# Real-image regression gate (the keystone CI suite for the alignment path).
# Single canonical baselines (panorama.png, pure-Rust ORB pixels).
cargo run -p aurastitch-tests --release -- --dataset real-boat

# Full-resolution real-photo gate (same suite, native 3888x2592 inputs; ~10s).
# Its 2.7px limit (`quality_lab.json`): ORB 1.71px, catches the historical
# frozen-focal-sweep failure mode (13.7px) with margin.
cargo run -p aurastitch-tests --release -- --dataset real-boat-fullres

# Two sets use public photos that are not in the repository: fetch them once
# (11 MB, checked against photos.json). Never commit them.
cargo run -p aurastitch-tests --release --bin fetch-photos
# Hard-capture gate (ADR-0049): handheld multi-row set; gates the
# overlap-guided pair expansion with a verified-pair floor.
cargo run -p aurastitch-tests --release -- --dataset real-library
# Wide-sweep gate: 265 degrees, also gates the automatic framing.
cargo run -p aurastitch-tests --release -- --dataset real-lookout

# Second-opinion differential gate (ADR-0034): same real-boat capture, materially perturbed ORB FeatureConfig
# (`datasets/real-boat-orb-perturbed/` + the quality_lab feature_config /
# ssim_reference harness knobs); must still converge (reprojection + loose
# gross-geometry SSIM vs the canonical real-boat baseline). Every-push CI.
cargo run -p aurastitch-tests --release -- --dataset real-boat-orb-perturbed

# Real-photo corpus gate (heavy tier; local payload, see corpus/README.md):
# full-resolution captures, each with a PTGui reference render and an accepted golden. Fresh align must reproduce the golden
# camera solution, export must reproduce the golden render, and wall times
# must stay within 15% of this machine's baseline. Run before pushing
# alignment/render changes; intentional output changes go through `accept`.
cargo run -p aurastitch-tests --release --bin corpus -- run

# Compatibility / validation spot checks
cargo test -p aurastitch-cli --test qtvr_export_cli_tests --test managed_config_cli_tests --test validate_cli_tests
cargo run -p aurastitch-cli -- validate --input <file-or-dir> --out validation_report.json

# Format
cargo fmt

# Lint (exactly as CI runs it; without -D warnings clippy exits 0 on warnings)
cargo clippy --workspace --all-targets -- -D warnings
```

Browser UI inspection notes:

- Use `cd crates/aurastitch-tauri && pnpm run browser:dev` when you want to inspect the React frontend in Chrome, Playwright MCP, or Chrome MCP without launching the Tauri shell.
- The browser harness opens `http://127.0.0.1:1420/?mode=browser-mock&tab=source_images` by default; switch tabs by changing the `tab=` query parameter.
- The `tab=` parameter selects the panel/workspace 1:1 (`normalizeUiTabId` in `crates/aurastitch-tauri/src/uiMode.ts`); `?tab=source_images` opens the Source Images panel.
- This mode is only for frontend debugging and inspection with mocked native APIs. It is not a supported browser product runtime and should not drive architectural assumptions about shipping the app on the web.

## Determinism + rendering notes

- Canonical observations live in `crates/aurastitch-core/src/observations/` and must remain deterministic for fixtures.
- Every dataset kind needs an entry in `dataset_suites!`
  (`crates/aurastitch-tests/src/main.rs`). Image gates check luma SSIM, color
  shift and alpha (`ssim.rs`). Sets with a reduced baseline also have a
  `native_detail.json` that catches blur at full size; `--update-baseline`
  rewrites both.
- Final render profiles live in `crates/aurastitch-core/src/final_render_baseline.rs` and `crates/aurastitch-core/src/final_render_quality/` (`render.rs` runs a render, `plan.rs` decides blend and tiles, `tile_loop.rs` runs the tiles, `tile.rs` is one tile).
- CLI selects profile via `--final-render-profile baseline|quality`.
- Dataset/baseline suites are gated behind `AURASTITCH_RUN_DATASETS=1`; if a change affects pixels, update or add a dataset in `crates/aurastitch-tests/` intentionally. Run `AURASTITCH_RUN_DATASETS=1 cargo test -p aurastitch-tests --release` after any render-default change — CI runs every dataset on a push that touches Rust code (job `datasets`), and the suites with their slow tests weekly (`baseline-suites`). Without the variable `cargo test` lists the suites as ignored.
- The weekly/manual `feature-gates` CI job clippy-gates and tests the optional feature surfaces (`gpu`/`wgpu`, `jxl-encode`) that default-feature builds never compile. GPU execution tests self-skip without a wgpu adapter, so that job always gates build+lint and gates execution only where an adapter exists. `jxl-encode` needs system libjxl >= 0.12 (macOS: `brew install jpeg-xl`; ubuntu runners ship 0.7 and cannot build it). Any new feature-gated crate must be added to that job explicitly.
- The weekly/manual `big-pano-stress` CI job (`workflow_dispatch` + weekly cron only) runs the `big_pano_stress` harness (`crates/aurastitch-tests/src/bin/big_pano_stress.rs`, env-gated `AURASTITCH_STRESS=1`: out-of-core stress, RSS ceiling, SIGKILL-resume byte-equivalence). The full dataset/baseline catalog with per-dataset gates lives in `crates/aurastitch-tests/README.md` .
- `ci.yml` runs what the changed files can affect; the rules are in `.github/scripts/plan.sh`, which compares a push with the last commit that passed. A new top-level path runs everything until it gets a rule there. Every push checks Linux and macOS (in a private copy macOS only runs by hand). GitHub sometimes has no free Mac and cancels the job after 15 minutes ("not acquired by Runner"): run `gh run rerun <run> --failed`. Windows only runs by hand (`scope=windows`).
- Baselines are single canonical files shared cross-platform (macOS aarch64 and Linux x86_64 render close enough for the SSIM gates; verified on the real-photo gates). Do not introduce per-platform baseline variants — they would hide platform-specific render bugs. Revisit only if a fresh baseline ever passes on one platform and fails on another; preferred escalations in order: tolerance-based comparison, structural-only checks locally with canonical baselines in CI, platform-suffixed variants with fallback + a manifest (last resort).

## Alignment / solver invariants

- V1 Kabsch + focal sweep is rotation-only. Anything needing camera
  translations (rigs, viewpoint correction, stereo) routes to the V2 solver
  (gated by `needs_translations` in `compute_bundle_adjust`). Do not route
  stereo through V1, and do not seed rig/stereo V2 solves from Kabsch — the
  stereo regression suite asserts on translations. (A rig without viewpoint
  images has none, and V2 chains its stations itself.)
- Framing lives in `align`/`stitch` (`panorama::compute_optimal_output` sets
  `editor.crop_rect`), not the render path (ADR-0004): the final-quality
  datasets supply cameras with no control points and expect full-canvas
  dimensions; render-path framing would break their baselines.
  Projection choice (ADR-0040): sets up to
  120° each way frame rectilinear, wider ones go rectilinear only on a coverage gain, then
  cylindrical.
- `auto_level_plan` takes the solved cameras: gravity is
  `R_solved·R_priorᵀ·y`, never the prior's own camera-up. A solve with pinned
  images must be turned onto their poses before its rotations are used
  (`adopt_rotations_around_pinned`, `anchor_to_fixed_prefix`).
- Leveling order for fresh rotation-only solves: gravity metadata
  (ADR-0017) > image lines (opt-in `level_from_lines`) > mean camera-up of
  the solved poses (ADR-0039). Keep the core `AlignmentPipeline` and the
  pipeline fresh-solve leveling in step: `align` frames from the core
  cameras, and a re-solve that levels differently renders the content off
  the framed canvas.
- After the focal sweep, `refine::refine_solution` refines every rotation,
  the shared focal and up to radial `k1`/`k2` jointly (ADR-0049; keeps the
  fewest radial terms within 3% of the best fit, so most wide-angle sets
  stay pinhole). Both `InitialPlacement` (`global_refine`) and the project
  pipeline's focal-sweep re-solve run it (k1/k2 lens locks respected; BA
  cache `ba:lm-v6`). Only the core pipeline then re-matches every unverified
  pair the solution predicts to overlap (`alignment/expand.rs`,
  `pair_expansion`) and re-solves, so a render-time re-solve can still differ
  slightly from `align`'s persisted solution. Refined poses may carry a
  `PinholeRadtan` lens. `align_paths` matches RAW sources on decodes without
  the DNG GainMaps.
- When the match graph stays disconnected after bridge, contrast and patch
  recovery, a last pass detects again with the keypoints spread over a grid
  (`KeypointSelection::SpatiallyEven`, ADR-0050), for scenes where sun glitter
  takes the whole keypoint budget. Keep it last and a retry: forced as the
  first pass it raised the mean error on five of six corpus sets.
- The fast alignment kernels (ADR-0053: one-pass Hamming matcher, bounded
  patch search, ORB stages, per-row resize) are pinned by tests to plain
  versions of the same stage. Keep both sides when changing one. A new patch
  score must keep `best_targets`' bound valid, and `evaluate_bridges` must only
  skip pairs an earlier acceptance made redundant.
- The reprojection error reported by alignment is the solver's own metric;
  the yaw-approximation `compute_reprojection_error` is `#[cfg(test)]`-only
  and must stay there.
- The mock build is the CI default and must keep passing. The deterministic
  grid detectors in `alignment/features.rs` (`detect_orb`/`detect_akaze`/
  `detect_sift`) are deliberate synthetic fixtures; `OrbRust` is the real
  detector. Don't "simplify" the mocks away without porting their tests.

## Gotchas

- Batch state, engine writer, and cache entry locks use persistent OS-locked
  files. A `.lock` file's existence or age is not ownership;
  never unlink it to release or steal a lock. Cache maintenance participates
  even with default/non-shared `CacheStore` settings. Scratch files hold OS
  locks through unlink; dropping an already-closed scratch handle must never
  delete a replacement file at its former path.
- Stage keys follow the pixels a stage receives. A step that changes the decoded
  images in place (EMoR bake, chromatic aberration) must call
  `mark_images_changed` on the project copy handed to later stages. Add a row to
  the table in `cache_key_tests.rs` when a stage starts reading a new field.
- Files from outside are read through `aurastitch_core::input_guard` (ordinary
  files only, checked ranges, announced size against file length). Adapter
  settings are combined only in `load_effective_adapters`; a project must never
  choose a program or loosen a check (ADR-0058). C ABI project slots are never
  freed; do not turn a handle back into a `Box`.
- Deghost gathering borrows native-precision sources and excludes uncovered
  alpha. Pipeline callers pass the project's integer input transfer policy
  to `gather_deghost_lumas_with_decode`; float inputs remain linear. The
  compatibility convenience APIs default to sRGB. Keep the policy in the
  deghost cache key and bump render compatibility when cached pixels change.

- Builds and renders need a lot of disk space (`target/` alone passes 10 GB,
  and the sidecar build in `crates/aurastitch-tauri/src-tauri/gen/cli-target/`
  takes about 12 GB). Check the free space before large renders, and delete
  your own probe renders and caches afterwards.
- Clear `<project_dir>/.aurastitch-cache` when iterating on BA/render: stale
  entries can mask changes, and a warm cache can make a regression look
  "fixed". Measure cold when benchmarking.
- `align` relativizes image paths to the project dir; keep the project where
  it can reach the images (or load it back from where `align` wrote it).

Project camera solutions:

- `align`/`stitch` persist solved cameras in `project.camera_solution`
  (per-image-id poses + an inputs fingerprint over the canonical control
  points JSON and per-image content hashes). Render/export honor a matching
  solution and skip bundle adjustment; edited control points or image
  content, self-calibration, fixed-image keep-existing, rigs, viewpoint
  correction, and stereo all re-solve as before.
- A solution covers the included photos only (ADR-0063). Test it with
  `camera_solution_is_current` on the whole project: a project cut down to its
  included photos has other positions and another hash. Saved projects must stay
  aligned: `tests/saved_projects_stay_aligned.rs` in `aurastitch-project`.
- The desktop stores matched points as `auto_<n>` (ADR-0064), and stored points
  switch automatic matching off, so an align job matches new photos itself. A
  photo that did not connect is excluded and carries `unplaced`.
- Without lens groups the inputs hash also covers lens model, focal length and
  field of view, because the solve infers the groups from them. The geometry of
  a RAW image's embedded lens profile counts too; `raw_preprocess` does not,
  because it leaves the geometry as it is. When the hash gains an input, add an
  `InputsHashRevision` so solutions fresh under the old form are re-stamped on
  load.
- When fingerprinting, materialize image content hashes first
  (`compute_image_hash_v2` + `record_image_hash_v2`) — the pipeline refreshes
  hashes at load, and a path-vs-content mismatch makes every stored solution
  look stale.
- Image identity is full-content: `compute_image_hash_v2`
  streams SHA-256 over the complete file with the hashed byte length mixed
  in, recorded under `hash_algorithm = "sha256-full-v2"`. The legacy
  `sha256-first-1mb` prefix digest is NOT content identity; the pipeline's
  hash refresh migrates v1 images to v2 once on load (algorithm mismatch
  triggers refresh even when mtime is unchanged), which invalidates cache
  keys and `camera_solution.inputs_hash` exactly once — that one-time
  re-solve/re-render is intended. Refreshable algorithms are only v1/v2:
  derived digests (e.g. the HDR `synthetic-bracket` merge) must never be
  re-hashed from disk. Hash each image at most once per operation; keep the
  materialize-hashes-first ordering above so fresh solutions don't look
  stale. Measured cost (2026-11-02, release): ~310 MB/s — a 6-image
  80 KB-JPEG project ~1.5 ms, a 9x25 MB DNG set ~0.7 s per full pass.
- Metadata vs bytes policy: filesystem metadata
  (mtime + size) is a PERFORMANCE HINT, never proof of content. The refresh
  (`refresh_image_hash_identities` in `aurastitch-project`; the pipeline's
  `refresh_stale_image_hashes` is a thin wrapper) reuses the recorded digest
  without reading bytes only when the recorded algorithm is v2 AND the
  recorded mtime AND the recorded size (`ImageRef::hash_size`) all match the
  file's current stat. Any metadata mismatch, any v1 digest, or a read/stat
  failure forces a full re-hash — and a FAILED verification (missing or
  unreadable source, transient I/O error) DROPS the recorded digest
  (`content_hash = None`); it is never silently kept as if current. After
  the refresh, the pipeline re-stats every verified image post-decode and
  fails the operation if a source changed inside the hash→decode window
  (safe failure; the residual race between that final stat and downstream
  pixel use is documented, not eliminated). Persistence: the pipeline works
  on an in-memory clone and never writes project files — a saving workflow
  persists refreshed identities (the desktop `save_session_project` refreshes
  before every save; CLI `align` records v2+mtime+size when it saves).
  Projects never re-saved keep re-verifying once per open (one full-hash
  pass), which is the designed cost of not persisting. Same-size
  same-nanosecond-mtime replacements remain theoretically undetectable by
  the hint — the documented granularity limit.

Blend and seams:

- Per-image gains go through `photometric/clip.rs` (ADR-0056), never
  `rgb *= gain`: clipped samples of integer sources fade to the panorama's
  white, float sources keep the plain gain. Pass the sample as decoded and after
  vignetting correction. Change the WGSL (`warp_sample.wgsl`) and GLSL
  (`shaders.ts`) mirrors with it; `clipped_white.rs` and the
  `rectilinear-pinhole-clipped` GL fixture pin them. Deghosting compares plain
  gains through `reconcile_clipped`.
- Blend params: `photometric.feather_radius` (weight-softening radius in px, `--feather-radius`; 0 = off, byte-identical legacy behavior) and `photometric.exposure_fusion` (`--exposure-fusion`; feeds score tiles from `blend::score` into the blenders and records winning-source indexes). The default fusion recipe weights by a Gaussian on sRGB-encoded luma × blurred-contrast^0.35, fuses in gamma code space and applies a ×0.925 code-space gain. `--exposure-fusion-algorithm ptgui12` selects `FusionAlgorithm::ExposureWeighted` (exposure weight only, linear light).
- EMoR photometric response (`photometric.response = "emor"` /
  `--photometric-response emor`, `epics/EMOR_FITTING.md`, `photometric/response_fit.rs`): opt-in joint
  deterministic-LM fit of EMoR inverse-response coefficients (published
  tables read from `AURASTITCH_EMOR_DIR`, not in the repo: no licence) + per-image
  exposure/WB/flare + per-lens-group vignetting; residuals are moved to
  pixel units (divided by `d ln g/dp`: the log-space objective collapsed
  developed-set curves into a plateau); linearizes inputs
  through the fitted curve via the existing `ResponseCurveAssetV1`
  decode path, then BAKES the gains/WB/fitted vignetting into the pixels
  and re-encodes through the reference forward response as
  `srgb_to_linear(f(E))`, so the render's sRGB encode writes `f(E)`
  (returned gains identity, fitted vignetting disabled);
  `"srgb"` default stays byte-identical; degenerate fits fall back to
  the exposure-only path with a warning. Fit cached as
  `response_fit:v1`; the mode is part of the exposure cache key.
  Tests use a synthetic model (`emor::use_synthetic_tables_for_test`); those
  that need the published tables are ignored, run them with `-- --ignored`.
- Gradient seam blending (`photometric.blend = "gradient"` / `--blend gradient`, `blend/gradient.rs`): opt-in
  gradient-domain seam corrector — hard seam cut composite (seam forced on,
  ownership crossfade disabled for this mode) + one smooth per-image
  correction field solved so colors agree across seams, gauge-anchored to
  the dominant image, junction-consistent by construction. In-memory RGBA8
  render path only (staged full canvas, ~13 B/px extra); RGB16/HDR outputs,
  planar mosaic and resume tile subsets are rejected with a clear error;
  previews render the whole canvas in one pass (no viewport-first frame);
  CPU-only (GPU untouched). Selectable in the desktop blend dropdowns. Default blend stays `multiband`
  (zero drift). Follow-ups: `epics/GRADIENT_SEAM.md`.
- Radiometric solves: the vignetting solve
  (`photometric/vignetting.rs`) carries shape regularizers as
  weighted least-squares rows — min-radius anchor, 8-point-grid smoothness,
  monotone hinge, outer-transmission endlimit floor — behind
  `optimize.vignetting_{anchor,smoothness,monotone,endlimit,endlimit_weight}`
  (defaults 64/0.01/64/0.25/64; calibrated to leave well-conditioned fits
  essentially unchanged). The automatic fit (`optimize.vignetting = auto`) also runs on
  developed TIFF/JPEG inputs (ADR-0041): area-sampled correspondences, joint
  per-image log-gain offsets, held-out validation at two clamps, one-stop
  cap on similarly exposed sets (over-cap curves are scaled to the cap;
  three frames minimum). Developed sets with no exposure reference hold
  the median exposure group's level (ADR-0042); RAW keeps its own anchor.
  New captures start at the source white balance (`wb_kelvin = 0`); old
  projects keep their authored Kelvin. The stored coefficients are the log TRANSMISSION
  curve (`P = ln T`, so a scene darkened by `exp(0.8r²)` fits `b1 = -0.8`);
  the monotone/endlimit hinges follow the transmission-curve sign. Samples at or above `photometric.saturation_threshold` (default
  0.999) are excluded from exposure, vignetting and EMoR fits. RAW flags
  use the normalized sensor signal before recovery and color conversion,
  and follow demosaic and geometric sampling. Other inputs use the
  working RGB threshold. Keep the sensor convention in the photometric
  keys and update render compatibility when output pixels can change.
- Radiometric sampling (ADR-0054): the overlap, exposure, and vignetting
  samplers share one deterministic grid sampler (`photometric/sampling.rs`) — the
  center pixel of each of `budget` square cells, sphere-direction reprojection, fisheye
  out-of-circle points skipped before capping, caps applied by stride
  thinning. Exposure and vignetting compare the mean of a small window
  (`sample_area`), never single pixels: point samples mistake a difference in
  sharpness or a few pixels of misregistration for exposure. No RNG in any photometric sampler. `samples_per_edge` stays
  the per-edge cap; `sample_grid` now selects the overlap-estimate point
  budget (roughly `sample_grid²`).
- Seam constraints (ADR-0032): project field
  `seam_constraints` carries a content-addressed PNG sidecar under `assets/`
  (16-bit label pins on the base canvas); the optimum seam finder honors the
  pins at every solver stage (greedy/ICM/cleanup/min-cut), constraint edits
  invalidate only the seam cache — never the camera solution — and the PE
  Seam tool paints/erases with one undo entry per stroke. Golden dataset:
  `seam-constraints-2`; `validate` knows the sidecar. A GPU fast seam solve is a measured NO-GO (ADR-0032 addendum) — do not reopen
  without new evidence.
- Quality render tiles are scheduled exclusively through `render::RenderChunkSchedule` (built on `aurastitch-storage::vchunk::ChunkPlan`); do not reintroduce hand-rolled tile loops.
- Final-render output bytes do not depend on the tile size (multiband halo + lattice-aligned work tiles); the default is `final_render_tile_size_for(out_w, out_h)` (1024, or 512 for outputs with fewer than twelve 1024 tiles) because the halo overdraw dominates small tiles. Renders whose low-texture halo exceeds 0.3 of that default take 1536 px tiles instead (`wide_halo_tile_size`), with fewer workers and the warp/blend parallel inside each tile; pools that already fill the cores run those nested loops inline (`inline_rayon_pool`). Re-verify identity across tile sizes on a real set after any change to halos or work-tile placement.
- The capture-pass blend (`MultibandShadowLimit`, automatic for RAW sets with a > 2x exposure spread and capture-pass motion) corrects bright handoffs BEFORE the blend (ADR-0046): `capture_highlight_offsets` estimates one highlight exposure offset per source from a 760 px spherical analysis, and `capture_highlight_boost` applies it per warped source sample (`bright_handoff::apply_highlight_offset`, fading in over luma 0.14..0.29); after the blend only `limit_blend_shadow_undershoot` runs. It needs no tile context, so these renders keep the plain pyramid halo. The old per-tile handoff (`correct`, sky fits, 448 px halo, ~2/3 of VV-015's render time) and the capture-pass low-texture softening are gone; do not reintroduce wide per-tile fields without measuring first.
- The CPU quality warp interpolates source coordinates on a canvas-aligned 8 px grid (`render/warp_grid.rs`, ADR-0043) with exact fallbacks: cells that fail the 0.05 px check, coordinates near an image edge, localwarp and per-pixel parallax planes. A cell that would project exactly is skipped when it lies wholly outside a pinhole image's viewing frustum (no lens model, no translation): the exact projections there all miss the frame, which is most off-axis cells on wide cylindrical canvases. Keep it canvas-aligned (tile/resume invariance), and verify any change against the exact warp (`grid_matches_the_exact_warp_and_ignores_the_tiling`, `off_axis_cells_of_a_wide_cylinder_skip_with_exact_coverage`). The grid warp visits (cell, image, pixel) in cell-major order (`WarpGrid::cell` + `cell_source_xy`, pinned to the per-pixel lookup by `cell_major_lookup_matches_the_pixel_lookup`); the per-sample body may only write its own pixel, or the order would start to matter. Tiles copy their warp out of a per-pass cache of 256 px canvas blocks (`WarpBlockCache` in `final_render_quality/warp_cache.rs`, `warp_rect_cpu` in `warp.rs` per block), so halo pixels are warped once instead of once per overlapping tile; this is byte-identical only because every warp output depends on the canvas pixel alone — keep `warp_rect_cpu` free of tile-dependent state. The cache stays off when its estimated live memory exceeds 1.2 GB (sets with many images per pixel, where the memory pressure cost more than it saved), and a block's one-time warp must not run rayon work (a waiting tile could deadlock on it).
- RAW-detail renders (local-contrast view transform) run in two passes (`DetailComposite` in `final_render_quality/detail_pass.rs`): tiles keep the blend halos and store their committed composite; pass B adds the filter's support from the stored neighbours. This is byte-identical to the single wide-halo pass only because the composite is tile-invariant — keep it that way, and check `raw_detail_two_pass_matches_single_pass_with_filters_and_threads` after any change to halos or the tile body.
- DNG lens shading (ADR-0047): the RAW decoder applies OpcodeList2 `GainMap`s (phone DNGs: one map per CFA phase) before demosaic, in DNG SDK coordinates relative to the active area, unclamped, after the sensor-clipping mask is taken. A source decoded with GainMaps reports `SensorClipping::lens_shading_applied`, and the automatic vignetting fit stands down for the set (the camera map takes precedence, like an embedded vignetting profile). Bump `RAW_COLOR_DECODE_VERSION` when decode pixels change.
- Automatic deghost regions (`deghost/coherent.rs`): a wide-margin motion region with no spanning source is split at half the margin; each group's donor is chosen on its narrow region and then extended over the full margin wherever that donor sees it. Keep the donor choice on the narrow region: a full-margin region that no source spans is exactly what the retry exists for.
- Automatic motion regions need three views on purpose (ADR-0060): with two, parallax looks like motion. Capture passes compare two passes and are the exception.
- Motion is found by luma or hue disagreement (ADR-0051). Colour widens regions, so its outcome only replaces the luma one where it adds at least a quarter more evidence and no subject that luma kept in one source gets split; without those guards VV-012 loses its dog's head and VV-017's crowd is reshuffled.
- With a seam map the warp only samples an image within the blend's reach of the area it owns (`render/seam_reach.rs`, ADR-0052). Anything new that reads the warped plates, or widens the weights, must extend that distance or make the map stand down (`BlendPlan::seam_reach` in `final_render_quality/plan.rs`); check byte identity against a build without the map.
- Time stitches against PTGui with `docs/review/tools/speed_vs_ptgui.py` (alternating cold runs on our geometry; needs Pillow + numpy and a quiet machine).
- Seam max-flow (`seam/graphcut.rs`): the returned cut is the unique minimal minimum cut, so any solver change that keeps the flow maximal keeps the pixels; `bk_cut_equals_edmonds_karp_cut_exactly` checks BK against Edmonds-Karp cut-for-cut. The per-pixel seam loops (greedy init, full-resolution repair) use the render's warp grid only for the covers/does-not-cover decision (`seam_band_grid`); costs still use the exact projection.
- Seam min-cut pairs run in waves of label-disjoint pairs (`mincut_pair_waves`): a pair's refine must read and write only its own two labels (`refine_label_pair_changes`). Anything that makes a pair read other labels breaks that exactness — run pairs sequentially if you need it.
- Seam alignment (`photometric.seam_align` / `--seam-align`, `render/seam_align.rs`, ADR-0061): on for new projects, absent = off and byte-identical. The bend may depend only on canvas, labels and frames, never on tiles. Measure the exposure offset on aligned windows only, or the shifts come out 1-2 px wrong. Keep the check beside the seam: without it unrelated texture gets bent. It stands down with exposure fusion, local warp and parallax planes; the GPU warp falls back to the CPU. Layer exports are not bent.
- Seam leveling (`photometric.seam_level` / `--seam-level`, `render/seam_level.rs`, ADR-0065): on for new projects, absent = off and byte-identical. One smooth gain field per frame and channel takes up what gain and vignetting leave at a seam in smooth places. It is applied to the warped tiles right before the blend (GPU and CPU) and, like the bends, may depend only on canvas, labels and frames. Measure sky steps with `docs/review/tools/sky_steps.py`.
- Graph-cut seam refinement: `SeamParams.mincut_band` / `photometric.seam_mincut_band` / `--seam-mincut-band` (library default 0 = off, new projects 8; ADR-0057). It runs after seam cleanup on cells of 16, 8 and 1 solve pixels; a cell with a pin is pinned. An edge costs `lambda` per pixel of seam plus `PairDisagreement`: take the absolute value before averaging, or objects seen in one frame become free. Edges to same-pair pixels outside the band must stay in the terminals, or the seam jumps to the rim. `tests/seam_mincut.rs` holds scenes with a known best seam.
- Seam solve precision : `SeamParams.precision_log2` (`<= 0`; exposed as `photometric.seam_precision` / `--seam-precision`, default 0 = full resolution, byte-identical). A negative value solves the whole seam (greedy init, 2-pass final ICM, cleanup/majority, min-cut) at `full/2^(-p)` with the `levels` pyramid extending coarser from that floor, then nearest-upscales the label map to full resolution; hard constraint pins keep their full-resolution contract (re-enforced on the upscaled map). Our costs are already scale-normalized — no threshold compensation is applied (rationale in the `SeamParams::precision_log2` doc comment).
- Opt-in watershed seam init: `SeamParams.init: SeamInit` (`greedy` default = the historical per-pixel argmin, byte-identical; `watershed` = deterministic marker-based watershed over the same per-pixel data cost, seeds = local minima with a fixed 5x5 window-prominence filter + constraint pins, flood = cost-ordered priority queue with row-major tie-breaks, unreached pixels fall back to greedy). Exposed as `photometric.seam_init` / `--seam-init`.
- Blend regression datasets: `final-quality-blend-feather-radius`, `final-quality-blend-exposure-fusion` (plus the pre-existing `final-quality-*` sets).

Legacy outputs:

- Legacy QTVR-style `.mov` helpers live in `crates/aurastitch-core/src/export/qtvr.rs` and are intentionally a strict, deterministic subset.
- Constraints: single `jpeg` sample track, `stco` offsets (file must be <4GiB).
- Desktop Create can optionally emit legacy QTVR sidecars, but only when the current output is spherical 2:1 equirectangular.
- Focused tests: `cargo test -p aurastitch-core --lib export::qtvr`.

Masks and patches:

- Masks are RGB masks (`--mask idx=path`): red excludes (255 fully excluded), green prefers (255 strongly preferred). They influence seam/blend and related stages.
- Patches are non-destructive overlays applied after blending (project assets, reorderable). Per-patch masks are supported.

Geometry assumptions:

- Viewpoint correction assumes a flat surface at Z=1 in world space for both bundle adjustment and rendering (see `ba/v2_objective.rs`, `ba/v2_pose.rs` and `render/warp.rs`).
- Local warp meshes are threaded through quality final render via `QualityRenderParams.localwarp`; keep canonical inputs deterministic for fixture stability.

GPU acceleration:

- Build with `--features gpu` (core/pipeline/cli).
- Runtime flag is `--gpu prefer|off` ("on" is an alias for "prefer"). The
  shipped desktop app defaults to GPU-prefer (ADR-0027); the CLI default
  stays `off`.
- Quality-render GPU coverage: warp sampling (pinhole + equidistant fisheye,
  ADR-0026), multiband blend (u8), the fill/tonemap/dither pixel stages, and
  the fused sRGB-encode stage (ADR-0029/0031), each with per-stage telemetry
  (`GpuStageReport`) and automatic CPU fallback. Out-of-core spill and
  planar-mosaic stay CPU. The GPU blend runs only in single-worker renders:
  a multi-worker tile pool blends on the CPU, which outruns the serialized
  device on every scorecard set (ADR-0038 addendum 2026-12-09) — measure
  against the CPU pool before routing more work to the GPU.
- `deghost_bias` is a proven GPU library deliberately NOT wired into the
  deghost stage (ADR-0029/0031: ~90% of deghost is f64 gather that must stay
  CPU) — do not wire it without re-measuring.
- CPU remains the reference path; GPU is acceleration with automatic fallback.

Color management:

- OCIO config parsing and view transforms live in `crates/aurastitch-core/src/color/`.
- The project field `color_management.ocio_config` is a path to an `.ocio` config (absolute or relative to the project directory).

Diagnostics artifacts:

- Prefer using `crates/aurastitch-diagnostics/` and schemas in `crates/aurastitch-project/` when adding new reports/support bundle content.
- Round-trip reimports store imported assets and audit JSON under `assets/roundtrip/`; preserve that layout when extending external editor workflows.
- Hooks write structured diagnostics under `<out_dir>/hooks/`; support bundles should keep including those artifacts.
- Compatibility artifacts/docs live under `docs/compatibility/`; keep the machine-readable matrix and validation checklist in sync with code/tests.

Interop / automation notes:

- External tool presets live in `external_tools.json`; layer/final round-trip manifests must stay versioned and deterministic.
- Hook configs live in `hooks.json` (user or project scope) and are opt-in twice: runner-level enable plus config `enabled=true`.
- Adapter programs and pins live in the user's `adapters.json`; a project's file only constrains them; treat invalid adapter config as an error rather than silently ignoring it.
- External adapters (`blend:*`, `cpgen:*`) are outside core determinism unless the backing tool version is pinned and verified.
- Per-project CP generator adapter selection persists in `control_point_assistant.generator_plugin`; unset means the built-in deterministic generator path.
- PTO / PTS support is a strict subset: parser validation is wider than the currently mapped Aura project bridge for image geometry, so do not assume full-fidelity PTGui/Hugin roundtrip.
- `.pts`-shaped JSON has a dedicated schema-pinned interop module: `aurastitch-core/src/interop/pts_json.rs` (`$schema` = `https://www.ptgui.com/schemas/project_v<NN>.schema.json`, read ceiling 55 (PTGui 13.x), write version 33 (PTGui 12.27); the writer emits the header fields `software` ("AuraStitch <crate version>"), `fileversion` (= the written schema N), `compatibleversion` (int 6), `compatibleapplication` ("PTGui 11") — types verified against PTGui 12.10/12.18-written files; `contenttype` = `com.ptgui.project[_pro]`). The CLI `pto --input <file>` command validates/inspects through it. PTGui project write-back: `export-ptgui` (`aurastitch-project/src/ptgui_project_writer.rs`, the inverse of `ptgui_pose_bridge`) writes an aligned project as a PTGui 12.27-loadable v33 project (poses incl. the editor global rotation as `Ry(yaw)·Rx(−pitch)·Rz(−roll)` (the order matters on pitched sets and output size does not test it; check geometry), lenses on a full-frame diagonal, control points, framing as `outputcrop`); PTGui 12 rejects fractional control-point coordinates, so they are rounded. Verified by PTGui 12.27 `-stitchnogui` stitching eight exports at exactly our output size. Rectilinear and equidistant fisheye lenses (`circularfisheye`/`fullframefisheye` with `cropcircleradius` in source pixels; verified by PTGui stitching the synthetic fisheye set, 0.96 correlation with our render); `align` frames and persists fisheye sets from the model-aware pipeline solve; radial `k1`/`k2` on pinhole lenses (the alignment's global refinement, ADR-0049) are written as fitted PTGui `a`/`b`/`c` (within 3 px over the frame; not yet verified by a PTGui stitch), `k3`/tangential terms are refused; exposure is not written; a manual white balance is written as per-image `photometric.whitepoint = {"temperature": K}` (the form PTGui 12.27's editor saves; as-shot stays `null`), which PTGui 12.27 standard displays but does not apply, GUI or headless; source masks are written as PTGui mask assets (`ptgui_mask.rs`, PTGui's own format), but masking is a PTGui Pro feature (PTGui FAQ 6.31), so PTGui 12.27 standard can neither show nor apply them (the separate `export-pto`/`import-pto` commands go through the legacy `.pto` text parser in `interop/pto`, not this module). 
- Managed defaults are resolved from the global config search path (including `AURASTITCH_GLOBAL_CONFIG_DIR`); use `cargo run -p aurastitch-cli -- config show` when diagnosing fleet config behavior.
