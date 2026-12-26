# AuraStitch

AuraStitch is a panorama stitcher written in Rust: a core library, a command-line tool and a desktop app.

## Documentation map

- `docs/` — topical reference: `architecture.md` (crate map + render pipeline), `cookbook/` (task recipes), `output_formats.md`, `interop_*.md`, `managed_configuration.md`, `compatibility/` (versioned compatibility matrix), `reference/` (third-party notices).
- `docs/dev.md` — development environment setup.
- `AGENTS.md` — notes for coding agents (commands, invariants, gotchas); start there when working on the code.
- `DECISIONS.md` — architecture decision records; `improvement_backlog.md` — open work.

## Quick start

Prereqs: a Rust toolchain and a system linker (`cc`). The desktop app also needs
Node 26 and pnpm 12.

```bash
# Align, frame and render a set of photos
cargo run -p aurastitch-cli --release -- stitch -i crates/aurastitch-tests/datasets/real-boat/*.jpg --out /tmp/boat.png

# The same in two steps, with a project file you can edit in between
cargo run -p aurastitch-cli --release -- align -i crates/aurastitch-tests/datasets/real-boat/*.jpg -o /tmp/boat.json
cargo run -p aurastitch-cli --release -- export --project /tmp/boat.json --out /tmp/boat.png --format png

# The desktop app
cd crates/aurastitch-tauri && pnpm install && pnpm tauri dev
```

Alignment is pure Rust (ORB features and our own bundle adjustment) and needs no
other library.

macOS is the main platform; Linux is tested in CI. The code also compiles on
Windows, but nobody tests it there regularly: expect rough edges.

### Checks

```bash
cargo test --workspace --exclude aurastitch-tauri
cargo run -p aurastitch-tests --release                          # all datasets against their baselines
cargo run -p aurastitch-tests --release -- --dataset real-boat   # one real-photo set
```

Without a subcommand the CLI also aligns and renders in one step, with explicit
output size and stage options (see [Final render](#final-render-cli)).

### Final render from control points

The `quality` final render profile is the quality-focused tiled renderer (exposure + seam + multiband).

```bash
cargo run -p aurastitch-cli -- \
  --input a.png b.png \
  --control-points cps.json \
  --final-render --final-render-profile quality \
  --final-width 4096 --final-height 2048 \
  --output pano.png
```

### GPU acceleration

GPU acceleration is opt-in in CLI builds (`--features gpu`) and is the shipped default in the desktop app (GPU-prefer). In the `quality` final render profile it accelerates the warp sampling stage plus the multiband blend and the fill/tonemap/dither pixel stages and the fused sRGB encode (each with per-stage telemetry and automatic CPU fallback; unsupported configurations stay CPU).

```bash
cargo run -p aurastitch-cli --features gpu -- \
  --input a.png b.png \
  --control-points cps.json \
  --final-render --final-render-profile quality \
  --final-width 4096 --final-height 2048 \
  --gpu on \
  --output pano.png
```

## Local development (Ubuntu 24.04 / arm64)

AuraStitch’s Rust-only crates build with just a compiler toolchain, but the full workspace includes the Tauri app, which pulls in system libraries (GLib, GTK, WebKitGTK, etc.). On Ubuntu 24.04 (“noble”), install:

```bash
sudo apt-get update
sudo apt-get install -y \
  build-essential \
  pkg-config \
  libglib2.0-dev \
  libgtk-3-dev \
  libwebkit2gtk-4.1-dev \
  libayatana-appindicator3-dev \
  librsvg2-dev \
  libssl-dev \
  patchelf
```

Common commands:

```bash
# Full workspace (includes Tauri crate)
cargo test --workspace

# Faster subset (core + CLI + baseline tests only)
cargo test -p aurastitch-core -p aurastitch-cli -p aurastitch-tests
```

## Local development (macOS / Apple Silicon)

For macOS, use the bootstrap script (it installs Homebrew dependencies used in this workspace, including `pkg-config`, `cmake`, and OpenSSL):

```bash
bash setup_env.sh
```

Then use:

```bash
# Full workspace tests (includes Tauri crate)
cargo test --workspace

# Tauri frontend tests
cd crates/aurastitch-tauri
pnpm install
pnpm test
```

## Desktop integrations

The desktop app exposes the external-editor, hook, and adapter workflows directly in Preferences.

- `external_tools.json`: editor definitions + handoff presets for final-output and layered round-trips
- `hooks.json`: opt-in pre/post automation hooks with runtime acknowledgement and test/preview support
- `adapters.json`: the programs, version arguments and pinned versions of blend and control-point generator adapters. Programs come from your own file only; the one in a project folder (`.aurastitch/adapters.json`) can require a version of a tool you have set up, or forbid unverified tools

Round-trip reimport stays strict by design:

- handoff reimport accepts only the manifest-tracked edited output; name it with `--edited` when it is not in the folder of the manifest
- layered reimport previews the mapping before apply and rejects unexpected extra files in the export folder
- support bundles include round-trip audit reports plus hook config artifacts when available

## Manual control points (CLI)

Control points are JSON (`ControlPoints`) and support two shapes:

**v1 (pairwise points):**

```json
{
  "version": 1,
  "points": [
    {
      "image_i": 0,
      "image_j": 1,
      "point_i": [10.0, 20.0],
      "point_j": [30.0, 40.0]
    }
  ]
}
```

**v2 (linked points, so that one feature can span several images):**

```json
{
  "version": 2,
  "points": [
    { "id": "a", "imageId": 0, "x": 10.0, "y": 20.0, "linkedTo": "b" },
    { "id": "b", "imageId": 1, "x": 30.0, "y": 40.0 }
  ]
}
```

Run:

```bash
cargo run -p aurastitch-cli -- \
  --input a.png b.png \
  --output out.png \
  --control-points cps.json
```

## Final render (CLI)

AuraStitch exposes two final render profiles:

- `baseline`: minimal tiled renderer (useful for debugging and faster iteration).
- `quality`: exposure + seam + multiband blending.

### Final render profile: `baseline`

```bash
cargo run -p aurastitch-cli -- \
  --input a.png b.png \
  --control-points cps.json \
  --final-render --final-render-profile baseline \
  --final-width 4096 --final-height 2048 \
  --output pano.png
```

### Final render profile: `quality` (default)

The `quality` profile adds:

- Exposure compensation (gain leveling across images)
- Seam finding (deterministic label map) honoring masks
- Multi-band blending integrated into the tiled renderer (tile halos + crop)

### Key flags (quality)

```bash
# Exposure compensation
--exposure-comp off|on|strong   # default: on
--exposure-mode scalar|rgb      # default: scalar

# Seam finding
--seam off|on                   # default: on (the new-project default everywhere; off = continuous overlap blend)
--seam-mode simple|graphcut     # default: graphcut (min-cut seam optimizer)
--seam-mincut-band N            # default: 8 (band-limited graph-cut refine after seam cleanup; 0 = off)
--seam-precision P              # default: -1 = half resolution (negative log2 downscale of the whole seam solve; must be <= 0)
--seam-align off|on             # default: on (bend neighbouring frames toward each other where near and far objects leave a step at a seam)
--seam-init greedy|watershed    # default: greedy (watershed = deterministic marker-based seam init)

# Blending
--blend feather|multiband|gradient  # default: multiband ("gradient" = opt-in gradient-domain seam corrector; in-memory RGBA8 renders only)
--multiband-levels N            # default: auto
--feather-radius N              # default: 0 (extra feather/halo width in px)
--exposure-fusion               # default: off (Mertens exposure-fusion blend scores)
--tile-size T                   # default: 1024 (512 for small outputs)

# Export
--output-format png|png16|jpg|tiff16|tiff16f|tiff32f|exr|dng|jxl|jxl16|jp2  # default: png
--colorspace srgb|linear        # default: srgb

# GPU acceleration
--gpu off|prefer                # default: off (on/auto alias prefer; device:<id> picks a GPU)
```

Notes:

- `--gpu on` requires building the CLI with `--features gpu` (otherwise it logs a warning and uses CPU).
- `jxl`/`jxl16` output requires the optional `jxl-encode` feature (system libjxl >= 0.12; see `docs/output_formats.md`). JXL-compressed TIFF/DNG is selected through the TIFF/DNG compression options.
- Current GPU render support is intentionally limited (spherical projection, editor-inactive view, no localwarp); unsupported configurations fall back to CPU.

### Debug artifacts (quality)

When running `--final-render --final-render-profile quality`, the CLI also writes best-effort debug artifacts next to the output:

- `<output_stem>.gains.json` (exposure solver results)
- `<output_stem>.seam.png` (pseudo-colored seam label preview)

### Regression runner (quality datasets)

The regression runner includes quality-render datasets (prefixed `final-quality-`):

```bash
cargo run -p aurastitch-tests -- --dataset final-quality-exposure-mismatch
cargo run -p aurastitch-tests -- --dataset final-quality-ghosting-mask
cargo run -p aurastitch-tests -- --dataset final-quality-parallax-edge
cargo run -p aurastitch-tests -- --dataset final-quality-blend-feather-radius
cargo run -p aurastitch-tests -- --dataset final-quality-blend-exposure-fusion
```

### BA backend selection

```bash
# In-process BA (pure Rust; default for final render)
--ba-backend inproc

# External BA over stdin/stdout JSON
--ba-backend external --ba-cmd /path/to/ba-binary --flag1 --flag2
```

### Masks

Input masks are RGB images:

- Red channel: exclude weight (255 = fully excluded)
- Green channel: include preference (255 = strongly preferred)

Note: patch masks use the Red channel as a direct inclusion weight (0 = none, 255 = full patch).

```bash
cargo run -p aurastitch-cli -- \
  --input a.png b.png \
  --final-render --final-width 4096 --final-height 2048 \
  --mask 0=mask0.png --mask 1=mask1.png \
  --output pano.png
```

### Fisheye / ultra-wide (heuristic)

```bash
cargo run -p aurastitch-cli -- \
  --input a.jpg b.jpg \
  --output out.png \
  --allow-fisheye
```

This enables a heuristic fisheye→rectilinear undistortion step when EXIF heuristics flag a likely fisheye/ultra-wide lens. It is not a calibrated lens model.

### HDR merge (bracketed exposures)

```bash
cargo run -p aurastitch-cli -- \
  --hdr-merge \
  --input dark.png bright.png \
  --exposure 1.0 4.0 \
  --output merged.png
```

### Project files (JSON)

The CLI can write a “project” JSON capturing inputs + params (and HDR bracket if `--hdr-merge` is used):

```bash
cargo run -p aurastitch-cli -- \
  --input a.png b.png \
  --output out.png \
  --write-project project.json
```

## Exports

In addition to `--final-render`, the CLI also exposes export subcommands for artifact bundles and per-image layers:

```bash
# Final panorama + artifact bundle
cargo run -p aurastitch-cli -- export --project project.json --out pano.png --bundle pro

# Per-image warped layers
cargo run -p aurastitch-cli -- export-layers --project project.json --out-dir layers/

# 360 outputs (equirect + cubemap). Writes `equirect.png` and `equirect.jpg` (with Photo Sphere XMP).
cargo run -p aurastitch-cli -- export360 --project project.json --out-dir out360/ --mode both

# Optional legacy output (compatibility only): also writes `qtvr.mov`.
cargo run -p aurastitch-cli -- export360 --project project.json --out-dir out360/ --mode equirect --qtvr

# Convert/extract a legacy QTVR-style `.mov` back to equirect and/or cubemap.
cargo run -p aurastitch-cli -- qtvr-convert --input out360/qtvr.mov --out-dir converted/ --mode both

# Validate exported files / interchange fixtures and write a JSON report.
cargo run -p aurastitch-cli -- validate --input out360/equirect.jpg --expect-photosphere --expect-icc --out validation_report.json

# Edit project metadata (GPS/heading/orientation) for export embedding
cargo run -p aurastitch-cli -- metadata --project project.json --lat-deg 37.5 --lon-deg -122.25 --heading-deg 90

# Minimal interop: export/import a strict PanoTools/Hugin/PTGui `.pto`/`.pts` subset
cargo run -p aurastitch-cli -- export-pto --project project.json --out pano.pto
cargo run -p aurastitch-cli -- import-pto --input pano.pto --out imported.project.json

# Inspect managed/global defaults resolution for fleet deployments
cargo run -p aurastitch-cli -- config show

# Support bundle zip (project + cached artifacts)
cargo run -p aurastitch-cli -- support-bundle --project project.json --out support.zip
```

## Interop and automation

AuraStitch also supports external tool workflows:

```bash
# Write a starter external-tools config, then inspect or dry-run a preset.
cargo run -p aurastitch-cli -- external-tools init
cargo run -p aurastitch-cli -- external-tools handoff \
  --project project.json \
  --preset lightroom_dng \
  --dry-run

# Export a final handoff manifest, then reimport the edited file as a non-destructive patch.
cargo run -p aurastitch-cli -- export \
  --project project.json \
  --out out.dng \
  --format dng \
  --handoff-manifest handoff.json
cargo run -p aurastitch-cli -- handoff-reimport \
  --project project.json \
  --manifest handoff.json

# Export layered assets, optionally generate a Photoshop bridge script, then reimport edits.
cargo run -p aurastitch-cli -- export-layers --project project.json --out-dir layers/
cargo run -p aurastitch-cli -- layers-bridge-photoshop --layers-dir layers/
cargo run -p aurastitch-cli -- layers-reimport --project project.json --layers-dir layers/

# Write and inspect opt-in hook configs.
cargo run -p aurastitch-cli -- hooks init --project project.json
cargo run -p aurastitch-cli -- hooks list --project project.json

# Enable hooks for a headless render.
cargo run -p aurastitch-cli -- headless --project project.json --out-dir out/ --hooks
```

Notes:

- Round-trip imports write audit reports and assets under `assets/roundtrip/`.
- Hook execution records are written under `<out_dir>/hooks/` and included in support bundles.
- `validate` writes a stable `ValidationReportV1` JSON report and also inspects TIFF/DNG container structure for strip/tile and BigTIFF issues.
- `.pto` / `.pts` interop is intentionally strict: AuraStitch preserves panorama size, filenames, control points, and basic pose, but does not yet round-trip full per-image lens geometry.
- Managed fleet defaults can be provided via `AURASTITCH_GLOBAL_CONFIG_DIR`; see `docs/managed_configuration.md`.
- External adapters are set up and pinned in your `adapters.json`; built-in adapter IDs include `blend:enblend-v1`
  and `cpgen:external-json-v1`.
- Detailed docs: `docs/output_formats.md`, `docs/interop_layers_roundtrip.md`,
  `docs/automation_hooks.md`, `docs/compatibility/compatibility_matrix.md`,
  `docs/managed_configuration.md`.

## Automation (headless + batch)

Automation entry points:

```bash
# Create a project via the alignment pipeline (alias: align)
cargo run -p aurastitch-cli -- create-project \
  --input a.png b.png \
  --output project.json \
  --template template.json

# Run a deterministic headless render with resume/checkpointing
cargo run -p aurastitch-cli -- headless \
  --project project.json \
  --out-dir out/ \
  --tile-size 512 \
  --checkpoint-every-tiles 32 \
  --resume

# Build a resumable batch queue by scanning folders
cargo run -p aurastitch-cli -- batch scan \
  --template template.json \
  --input-dir jobs_root/ \
  --output-dir batch_out/ \
  --pattern "*.jpg" \
  --state batch_out/state.json

# Run (or resume) the batch queue
cargo run -p aurastitch-cli -- batch run \
  --state batch_out/state.json \
  --cache-dir batch_out/.aurastitch-cache
```

## Publish to web (viewer bundle)

Export a self-contained folder with `index.html`, `viewer.js`, `config.json`, and JPEG assets:

```bash
cargo run -p aurastitch-cli -- export-web \
  --project project.json \
  --out-dir web_bundle/ \
  --mode auto

python -m http.server --directory web_bundle/ 8000
```

AuraStitch uses the `image` crate for encoding in most paths (output format inferred from the output file extension). The `quality` final render profile uses `--output-format` to select the output container/bit depth.

## GPU preview (standalone)

```bash
cargo run -p aurastitch-wgpu-preview --features wgpu -- preview --image /tmp/out.ppm
```

## GPU render

The GPU render path is implemented as WGPU compute kernels in `crates/aurastitch-gpu/` and is wired into the `quality` final render profile behind a feature gate.

```bash
# Run unit tests for the GPU kernels (skips at runtime if no adapter is available)
cargo test -p aurastitch-gpu --features wgpu

# Build/test quality render with GPU support enabled
cargo test -p aurastitch-core --features gpu
cargo test -p aurastitch-cli --features gpu
```

### GPU tools (optional)

Blend two images on the GPU using a mask (red channel as blend weight in [0,1]):

```bash
cargo run -p aurastitch-wgpu-preview --features wgpu -- blend \
  --image-a a.png --image-b b.png --mask m.png --output out.png
```

Convert an equidistant fisheye image into an equirectangular panorama using the GPU compute shader:

```bash
cargo run -p aurastitch-wgpu-preview --features wgpu -- fisheye-to-equirect \
  --image fisheye.png --fov-diag-deg 160 --width 2048 --height 1024 --output pano.png
```

## External BA JSON boundary

`aurastitch-core` includes an external-process BA adapter (`ExternalProcessBundleAdjuster`) plus a simple prototype binary (`aurastitch-ba-proto`) that round-trips `observations::schema::ObservationsV1 -> BundleResultV1` over stdin/stdout JSON. This is the intended on-ramp for a future Ceres-backed process without committing to in-process C++ FFI yet.

## Desktop app

The UI lives in `crates/aurastitch-tauri/` with a Tauri v2 backend in `crates/aurastitch-tauri/src-tauri/`.

Run locally:

```bash
cd crates/aurastitch-tauri
pnpm install
pnpm tauri dev
```

`pnpm tauri dev` starts the Vite dev server automatically via Tauri's `beforeDevCommand`; do not run `pnpm run dev` separately for normal desktop development.

Opening `http://localhost:1420` directly in a browser is not a supported app runtime. The frontend expects the Tauri desktop runtime and native IPC/window APIs.

## Licence

AuraStitch is free software under the
[GNU General Public License, version 3 or later](LICENSE). Third-party data and
its terms: [third-party notices](docs/reference/third_party_notices.md).
See [CONTRIBUTING.md](CONTRIBUTING.md) before you send a change.

AuraStitch is an independent project, not connected to the makers of PTGui,
Hugin or Lightroom; their names appear only to describe file formats and
comparisons.
