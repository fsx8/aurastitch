# Split `aurastitch-core` into smaller crates

No crate has been extracted yet. Prepared: `ba` and `final_render_quality` are
directories of modules without cycles, the y-up bearing functions are in
`lens/model.rs`, and `aurastitch-project/src/lib.rs` is split into modules. Each
slice can ship alone and leaves the workspace green.

## Why

`crates/aurastitch-core` has about 129k lines of `src/` in one
crate. Measured on Apple M1 (2026-12-11, warm incremental): a one-line
body edit in core rechecks dependents of the CLI in 7.3s vs 2.3s for a
CLI-local edit, and core test/clippy units are the largest single-crate
compile/link units in the workspace. Splitting foundational modules into
their own crates lets Cargo recompile only the edited subcrate plus
metadata-only dependents, and parallelizes cold builds across crates.

Note the limits: warm `cargo check -p aurastitch-core --lib` is already
~1.8s (incremental), and `[profile.dev] debug = "line-tables-only"`
(2026-12-11) cut warm core builds 16.4s -> 2.8s. The split targets the
remaining structural costs (dependent rechecks, clippy/test link units,
cold-build parallelism), not check latency.

## Coupling audit (2026-12-27)

Lines of `src/` per top-level module: alignment 18.0k, export 14.1k,
final_render_quality 11.2k, photometric 9.0k, seam 8.2k, render 7.6k, ba 7.1k,
blend 6.7k, raw 6.3k, color 4.2k, deghost 3.8k, hdr 2.8k, exif 2.5k,
panorama 2.4k, lens 2.3k, input 2.3k, fill 2.2k, observations 1.7k.

Dependencies below are those of non-test code. Read `use crate::{…}` groups and
the root re-exports (`crate::Error`, `crate::Projection`) when checking them; a
search for `crate::<module>::` alone misses both.

- No dependency on other core modules: `error` (only `image::ImageError`),
  `input_guard`, `dither`, `euler`. The tests of the last three call into
  `input`, `color` and `panorama`; those tests stay in core or move to an
  integration test.
- `input_guard` is used across core, among others by `exif.rs`, `color/icc.rs`
  and `color/ocio.rs`, so it has to move with the foundations.
- `types`: the leaf enums and structs are free, but `StitchParams` names
  `control_points`, `photometric`, `hdr`, `raw`; `CameraPose` names
  `lens::LensParams` and `color::ChromaticAberrationParams`; `BundleResultV2`
  names `lens::LensGroup`. These are struct fields, not conversions.
- `control_points` uses `error` and `types` (`CameraPose`, and
  `BundleResultV1` which holds it), so it can only follow `lens`.
- `control_point_table` uses `observations`, which uses `ba`, `alignment`,
  `lens`, `metrics` and `control_points`.
- `flow` uses `panorama`, `localwarp`, `render`, `photometric` and `types`.
- `exif` uses `raw::RawProcessor::is_raw_extension`,
  `input::is_heif_extension`, `input_guard` and `error`.
- `lens` uses `exif::ExifSummary` (`grouping.rs`), and `lens/model.rs` embeds
  `photometric::vignetting::VignettingParams` and
  `color::ChromaticAberrationParams`: a lens <-> color/photometric cycle.
- `color` uses `lens`, `seam::cost::sample_bilinear_f32` (`ca/estimate.rs`),
  `blend::{box_blur_weights, bright_handoff::local_extrema}`,
  `panorama::EditorState` and `Projection` (`local_contrast.rs`).
  `local_contrast` and `icc::apply_input_profile` are `pub(crate)` and called
  from modules that stay in core, so both would have to become `pub`.
- `render` and `seam` use each other: `render` takes `SeamMap` and samplers from
  `seam::cost`; `seam` takes `MaskImage`, `warp_grid` and `bearing_from_pixel`
  from `render`.
- `ba` and `alignment` use each other: `ba/straightening.rs` takes
  `apply_world_rotation`, `rotation_leveling_up_to_world_up` and
  `AUTO_LEVEL_MIN_TILT_DEG` from `alignment::metadata_placement`.

## Staged slices (in dependency order)

Each slice: pure move, core re-exports the module (`pub use
aurastitch_<name> as <name>;`) so `crate::<name>::…` and
`aurastitch_core::<name>::…` paths keep working unchanged downstream;
no logic changes; no pixel-affecting changes.

1. **Foundations** — extract `error`, `input_guard` and the leaf types of
   `types` (`Projection`, `FeatureDetector`, …) into `aurastitch-foundation`
   (deps: serde, thiserror, image). `StitchParams`, `CameraPose` and the result
   types that hold lenses stay in `aurastitch_core::types`, which re-exports the
   leaf types.
2. **Utility leaves** — `dither` and `euler`. Nothing else qualifies yet.
3. **exif** — after slice 1; move the two extension predicates
   (`is_raw_extension`, `is_heif_extension`) into foundation or exif.
4. **lens** — after slices 1+3; move `VignettingParams` and
   `ChromaticAberrationParams` to foundation (or lens) to break the cycle.
   `bearing_from_pixel_yup` and `bearing_to_pixel_yup` need to become public.
   `CameraPose` and `control_points` can follow.
5. **color** — after slice 4; relocate `sample_bilinear_f32`, box-blur
   weights/local extrema, and the `EditorState` use (view-transform params
   should take plain values, not the editor struct).
6. **Giants last** — `alignment`, `export`, `final_render_quality`,
   `photometric`, `seam`, `blend`, `render`, `ba`, and with them `flow`,
   `observations` and `control_point_table`. Break the two cycles first: what
   `seam` and `render` share goes into a render-primitives crate, and the three
   leveling items move below both `ba` and `alignment`.

## Per-slice gates

- `cargo clippy -p <new crate> -p aurastitch-core -- -D warnings` clean;
  `#![forbid(unsafe_code)]` on each new crate that does not need FFI.
- `cargo test -p <new crate> -p aurastitch-core --lib` green.
- Downstream spot check: `cargo check -p aurastitch-cli -p
  aurastitch-pipeline -p aurastitch-project` (re-export paths).
- No dataset/baseline regeneration: moves are behavior-identical; if a
  baseline moves, the slice touched logic — stop and investigate.
- One commit per slice (`core: extract aurastitch-<name> from
  aurastitch-core`).

## Workspace wiring per slice

- New member in root `Cargo.toml` `members` (and `default-members`
  unless Tauri-like opt-in), `edition.workspace = true`, version pinned
  to the workspace `0.1.0`.
- `aurastitch-core` depends on it via workspace/path dep; remove now-
  unused direct deps from core only when truly unreferenced (check with
  `cargo udeps` if available, else grep).
