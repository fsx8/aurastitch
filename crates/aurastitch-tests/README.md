# AuraStitch tests (baseline-driven)

This crate contains:

- `datasets/`: small reference image sets (synthetic by default)
- `baseline/`: immutable baseline panorama outputs
- `scripts/gen_synthetic_datasets.py`: regenerates the synthetic datasets + baselines

## Big-panorama stress harness (`src/bin/big_pano_stress.rs`)

Renders a deterministic synthetic fisheye scene to a very large
canvas through the pipeline's out-of-core tiled final-render path, sampling
the render worker's RSS (default ceiling 12 GiB, SIGKILL on breach), preflighting
a disk budget, and proving kill-and-resume equivalence (SIGKILL mid-render at a
tile-checkpoint boundary, resume, byte-for-byte comparison against an
uninterrupted control render). It writes `stress_report.json` (canvas, tiles,
peak RSS/disk, wall time, resume result) into the run directory.

Gated behind `AURASTITCH_STRESS=1` so it never runs in CI by accident:

```bash
AURASTITCH_STRESS=1 cargo run -p aurastitch-tests --release --bin big_pano_stress
```

Scale-up knobs (`--width`, `--height`, `--tile`, `--rss-ceiling-mb`,
`--disk-margin-mb`, `--kill-after-tiles`, ...): see `--help` and the module
docs. Release builds default to a 30000x15000 canvas; debug builds to a
reduced 4096x2048 so a default run completes quickly.

Baselines are stored as uncompressed PPM/PNG exactly as the render path wrote
them — do not "optimize" them into other formats: baseline bytes feed the
SSIM/byte-exact comparisons, and any conversion risks silent pixel drift.
Real-photo baselines are single canonical files (`panorama.png`, the
pure-Rust ORB pixels) because the ORB is the only real detector.

## Real-photo corpus gate (`src/bin/corpus.rs`)

The heavy tier: full-resolution real captures (private captures plus the public samples), most with PTGui reference renders and an
accepted AuraStitch golden, under `<repo>/corpus/` (local payload; only the
manifest, case projects and per-machine timings are committed). `run` checks
that a fresh align reproduces the golden camera solution, that export
reproduces the golden render, and that align/render wall times stay within
15% of this machine's recorded baseline; `accept` records intentional changes;
`import` adds a new case from a folder of frames. Layout, gates and the
add-a-case workflow: [`corpus/README.md`](../../corpus/README.md).

```bash
cargo build -p aurastitch-cli --release
cargo run -p aurastitch-tests --release --bin corpus -- run
```

## Dataset catalog

One committed dataset per risk category at least, each with documented
expected behavior and thresholds. Default build unless noted;
per-dataset READMEs under `datasets/<name>/` carry the gate details.

| Category | Dataset(s) | Pipeline | Gate / threshold |
| --- | --- | --- | --- |
| Baseline sanity | `indoor-5`, `outdoor-5`, `low-texture` | MockPreview | reprojection <= 1 px + SSIM >= 0.999 |
| Handheld parallax | `synthetic-photo-parallax`, `final-quality-parallax-edge` | RealPhotoStitch / FinalQualityRender | reprojection <= 3 px + canonical SSIM baseline; pins the rotation-only residual band |
| Rolling shutter | `synthetic-photo-rolling-shutter` | RealPhotoStitch | same gates; catches solve collapse under the RS perturbation |
| Multi-row | `synthetic-photo-multirow` | RealPhotoStitch | 3x2 yaw/pitch grid; real ORB solve, reprojection <= 1.6 px, non-degenerate framing + opaque coverage (full-canvas render), canonical SSIM >= 0.995 |
| Fisheye / ultra-wide | `synthetic-photo-fisheye` (+ `calibration-fisheye` for radtan fits) | FisheyeSolve | `orb_rust` alignment; solve THROUGH `LensModelKind::FisheyeEquidistant` sub-pixel (< 1.0 px), fisheye lens carried on every solved camera, yaw span 28 deg +- 1.5; metric baseline; the render covers what the lenses see, SSIM >= 0.99 |
| Dual-fisheye / one-shot 360 | `dual-fisheye-oneshot` | DualFisheyeSplit | byte-exact eye extraction vs the committed expected renders (incl. the `flip_back_horizontally` convention), EXCLUDE-polarity circular auto masks, overlap metadata; rig-prior one-shot SOLVE pins the known rig geometry (zero ring CPs — the prior carries it, ADR-0032) with fisheye lens on every pose; full-360 render coverage floors + pipeline-scale gate (2048px eyes through the default quality stages) |
| HDR brackets | `final-quality-hdr-brackets` | FinalQualityRender (merge + tonemap) | EV count + strictly ascending order asserted; merge recovers the EV=1.0 bracket over unsaturated pixels (mean rel err <= 10%, measured 0.23%); exposure fusion keeps the scene and exposes more of it well than any bracket; SSIM >= 0.995 |
| Moving subjects | `final-quality-moving-subject` (+ `final-quality-smartmask-moving` at fixture scale) | FinalQualityRender + deghost eval | honest gate = machinery sanity, not seam beauty: deghost must flag the moved disc and the suggested exclude masks must cut the ghost metric to a quarter or less (require_nonempty + require_improvement) + SSIM baseline; visual correctness stays a manual-review step (`target/aurastitch-tests/render/`) |
| Patch retouch | `final-quality-patch-content` (+ `final-quality-patch-retouch`, `final-quality-tripod-patch` for SSIM regression) | FinalQualityRender | patch-free control byte-identical outside the patch regions, >= 90% of region pixels changed, region mean color within 40/channel of the marker — patched pixels == patch content (feather 0, opacity 1) |
| Huge / out-of-core | `out-of-core-spill` | OutOfCoreRender | 1536x768 canvas through the disk-backed `MemmapTiledOutput` byte-identical vs the in-memory control; tile schedule >= 288 chunks, work-pixel-budget banding >= 1152; SCALING KNOB: `final_width`/`final_height` in `out_of_core.json` (for very large canvases + RSS/resume proofs use the stress harness above) |
| Real photographs | `real-boat`, `real-boat-fullres` | RealPhotoStitch | reprojection <= 1.3 px (2.7 px fullres) + reviewed SSIM baselines (see Panorama Quality Lab below); `real-boat` also renders with other blends and with the stored camera solution |
| Real photographs, downloaded | `real-library`, `real-lookout` | RealPhotoStitch | the settings of `stitch`; verified-pair floors, a field-of-view floor for the 265 degree sweep, reprojection <= 3.5 and 6 px + reviewed SSIM baselines. Photos come from `fetch-photos` (see below) |
| Real-photo second opinion  | `real-boat-orb-perturbed` | RealPhotoStitch | the `real-boat` capture through a materially perturbed ORB `FeatureConfig` (`quality_lab.json` `feature_config` override): reprojection <= 4 px + loose gross-geometry SSIM vs the canonical `real-boat` baseline (1/8-downscale mean, floor 0.75) + own reviewed baseline |
| Coarse seam coverage | `final-quality-coarse-seam-coverage` | FinalQualityRender | diagonal red/green mask must affect ownership; repaired coarse graph-cut must preserve every pixel covered by a seam-off reference; a block-origin reconstruction must expose holes; SSIM >= 0.995 |
| Seam constraints | `seam-constraints-2` | SeamConstraints | render SSIM vs baseline (pixels change when a user constrains), pin respect through the solved seam map (every pin maps to its label through the render path), alignment metrics pinned (constraint edits never disturb the camera solution) |
| Sequence drift | `sequence-timelapse-3f`, `sequence-video-3f` | SequencePack | per-frame drift metrics pinned vs baseline |
| Rig preview | `rig-preview-2x2` | ProjectPreview | alignment metrics + SSIM |
| Planar mosaic | `planar-mosaic-*` | PlanarMosaic | solution matrices + SSIM |
| Alignment assistant | `alignment-assistant-*` | AlignmentAssistantPack | assistant expectations (pairs, counts) |
| Lens calibration | `calibration-wide`, `calibration-fisheye` | CalibrationFit | focal length within 1 px and k1/k2 within 0.002 of the lens the samples were made with; mean error within 0.03 px of the baseline |

All these datasets are deterministic (hash-texture synthetic generators,
seeded/no-RNG; regenerate via
`cargo run -p aurastitch-tests -- --generate-synthetic-photo <kind>` with
kind = `fisheye | multirow | dual-fisheye | hdr-brackets | moving-subject |
patch-content | out-of-core`) and run CPU-only in the default build — the
`gpu` feature is irrelevant to their gates (the out-of-core render forces
`gpu: false`). They are exercised from `cargo test` under
`AURASTITCH_RUN_DATASETS=1` by the `dataset_suites!` in `src/main.rs`, one per
pipeline; `every_dataset_belongs_to_a_suite` fails when a new kind has none.

An image comparison (`src/ssim.rs`) checks more than the SSIM of the table,
which only sees luma. It also fails on one bad 16 px tile, on a color shift of
4.5 codes in a tile or 1 over the image, on a pixel that is 60 codes off, on
more than 0.1% of the covered pixels being 16 codes off, and when alpha changes
in more than 0.1% of them. Linux and macOS measure the same to two digits.

## Run

```bash
cargo run -p aurastitch-tests
```

## Running From `cargo test`

By default, `cargo test -p aurastitch-tests` only runs logic/unit tests.

The dataset suites are slow without optimisation, so they are listed as ignored unless an
environment variable is set. With it, a set whose photos were not fetched fails.

Enable dataset suites explicitly:

```bash
AURASTITCH_RUN_DATASETS=1 cargo test -p aurastitch-tests
```

Notes:

- To run a single dataset end-to-end (writes artifacts like `diff/` and `metrics/`):

```bash
cargo run -p aurastitch-tests -- --dataset final-quality-parallax-edge
```

- To update baselines:

```bash
cargo run -p aurastitch-tests -- --update-baseline
```

## Regenerate synthetic baselines

```bash
python3 crates/aurastitch-tests/scripts/gen_synthetic_datasets.py
cargo run -p aurastitch-tests -- --update-baseline
```

## Panorama Quality Lab (real photographs)

The quality lab exercises the product-shaped path on the `real-boat`,
`real-library` and `real-lookout` captures: feature detection,
matching, bundle adjustment, auto-framing, exposure/seam/blend, and the actual
8-bit final renderer. It checks alignment health and compares the panorama to
a reviewed image baseline with SSIM. This is the regression guard for visual
failures that can pass a reprojection-only test.

The baseline images of the three large sets are reduced to a few megapixels,
which hides blur and doubled edges. `native_detail.json` next to them holds the
mean luma step between neighboring pixels in every 256 px block of the
full-size panorama; the total may change by 3% and a block by 20%.

It runs in the default build (pure-Rust ORB detector):

```bash
cargo run -p aurastitch-tests --release -- \
  --dataset real-boat \
  --artifacts-dir target/quality-lab
```

`real-library` and `real-lookout` use photos from Wikimedia Commons that are
not in the repository. Download them once (11 MB); every file is checked
against the SHA-256 in the dataset's `photos.json`:

```bash
cargo run -p aurastitch-tests --release --bin fetch-photos
```

Without them the two sets are left out of runs over all datasets, and asking
for one by name says what to do. The review artifacts include
the aligned project, matching diagnostics, production panorama, optional
render-variant comparisons, report, and a diff image on an SSIM failure.
Reviewed baselines live under `baseline/real_photo/`; refresh one only after
visually reviewing the newly rendered artifact:

```bash
cargo run -p aurastitch-tests --release -- \
  --dataset real-boat --update-baseline \
  --artifacts-dir target/quality-lab-review
```

### Second-opinion gate (`real-boat-orb-perturbed`)

After the OpenCV retirement (ADR-0034) no second feature distribution hits
bundle adjustment; AKAZE once caught the real focal-sweep solver bug that the
ORB solve missed (ADR-0009). This gate restores a *differential* signal: the
same `real-boat` capture runs through a materially perturbed pure-Rust ORB
`FeatureConfig` (deeper pyramid, denser scale ladder, much stricter corner
threshold, different BRIEF seed — see the dataset README) and must still
converge to the same geometry: reprojection <= 4 px, a loose gross-geometry
SSIM against the canonical `real-boat` baseline (1/8-downscale mean, floor
0.75), and its own reviewed baseline at the standard floor.

```bash
cargo run -p aurastitch-tests --release -- \
  --dataset real-boat-orb-perturbed \
  --artifacts-dir target/quality-lab
```
