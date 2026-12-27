# Split `aurastitch-core` into smaller crates

No crate has been extracted yet. Prepared: `ba` and `final_render_quality` are
directories of modules without cycles, the y-up bearing functions are in
`lens/model.rs`, and `aurastitch-project/src/lib.rs` is split into modules. Each
slice can ship alone and leaves the workspace green.

## Why

`crates/aurastitch-core` is 132k of the workspace's ~321k lines in one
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

## Coupling audit (2026-12-11, `crate::` reference counts)

Top-level modules, LOC / outbound refs to other core modules / inbound:

- alignment 16499 / 83 / 10 — export 14092 / 135 / 12 — final_render_quality
  10051 / 390 / 14 — photometric 8509 / 115 / 35 — seam 8341 / 92 / 30 —
  blend 7012 / 20 / 89 — render 5817 / 85 / 144 — ba 5456 / 126 / 42 —
  color 4222 / 5 / 275 — raw 4123 / 20 / 25 — deghost 3516 / 69 / 8 —
  hdr 2787 / 13 / 51 — exif 2494 / 2 / 111 — panorama 2319 / 31 / 173 —
  lens 2302 / 3 / 209 — fill 2229 / 10 / 59 — input 2136 / 96 / 41 —
  observations 1738 / 20 / 15 — types 333 / 11 / 109 — error 52 / 0 / 0
  (inbound counted via `crate::Error` missed the scan; `Error` is in fact
  referenced workspace-wide).

No large module is a clean leaf. The blockers are foundation types:

- `error::Error` (self-contained except `image::ImageError`) is the return
  type of lens/exif/color-adjacent APIs (`lens/defish.rs`,
  `lens/fisheye.rs`, `exif.rs`).
- `types::Projection` is used by `color/local_contrast.rs`.
- `lens/model.rs` embeds `photometric::vignetting::VignettingParams` and
  `color::ChromaticAberrationParams` — lens <-> color/photometric cycle.
- `color/ca/{estimate,model}.rs` use `lens::LensParams`;
  `color/ca/estimate.rs` uses `seam::cost::sample_bilinear_f32`;
  `color/local_contrast.rs` uses `blend::{box_blur_weights,
  bright_handoff::local_extrema}` and `panorama::EditorState`.
- `exif.rs` uses `raw::RawProcessor::is_raw_extension`,
  `input::is_heif_extension`, and returns `input` analysis types.
- `ba/straightening.rs` uses
  `alignment::metadata_placement::apply_world_rotation` while `alignment` uses
  `ba`. Move that function to a lower module before extracting either.

## Staged slices (in dependency order)

Each slice: pure move, core re-exports the module (`pub use
aurastitch_<name> as <name>;`) so `crate::<name>::…` and
`aurastitch_core::<name>::…` paths keep working unchanged downstream;
no logic changes; no pixel-affecting changes.

1. **Foundations** — extract `error` + the leaf types of `types`
   (`Projection`, `FeatureDetector`, …) into `aurastitch-foundation`
   (deps: serde, thiserror, image only for `ImageError`). Break the
   `types` -> photometric/hdr/lens/raw/color edges first by moving those
   conversion impls to the owning modules in core.
2. **Utility leaves** — `dither` (547 LOC, outbound: color only),
   `euler`, `flow`, `control_points`/`control_point_table` after slice 1.
3. **exif** — after slice 1; move/duplicate the two extension predicates
   (`is_raw_extension`, `is_heif_extension`) into foundation or exif.
4. **lens** — after slices 1+3; move `VignettingParams` and
   `ChromaticAberrationParams` to foundation (or lens) to break the
   lens <-> color/photometric cycle. `bearing_from_pixel_yup` and
   `bearing_to_pixel_yup` need to become public.
5. **color** — after slice 4; relocate `sample_bilinear_f32`, box-blur
   weights/local extrema, and the `EditorState` use (view-transform
   params should take plain values, not the editor struct).
6. **Giants last** — `alignment`, `export`, `final_render_quality`,
   `photometric`, `seam`, `blend`, `render`, `ba`: split only along the
   seams the earlier slices expose; expect internal interface crates
   (e.g. a render-primitives crate) rather than one move per module.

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
