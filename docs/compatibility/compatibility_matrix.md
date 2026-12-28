# Compatibility Matrix

This document codifies "works in the real world" as a versioned release artifact.

Source of truth (machine-readable):

- `docs/compatibility/compatibility_matrix.json`

The JSON is validated in CI so format/interop changes must update the matrix.

## 0.1.0 (unreleased)

### Inputs (raster)

Common supported raster inputs (best-effort; see `crates/panobella-core/src/input.rs` for codec details):

- `jpg`/`jpeg`, `png`, `tif`/`tiff`, `ppm`
- HDR inputs supported in the decode layer include `exr` and Radiance `hdr`.

### Outputs

Supported export formats (`--output-format png|png16|jpg|tiff16|tiff16f|tiff32f|exr|dng|jxl|jxl16|jp2|psd|psd16|psb|psb16`):

- LDR: `png`, `png16`, `jpeg`, `tiff16` (8/16-bit), `tiff8` (Create-flow TIFF flavor), `jp2` (JPEG 2000 lossless), `jxl`/`jxl16` (JPEG XL; encode is the feature-gated `jxl-encode` surface — feature-off builds error actionable)
- Photoshop: `psd`/`psd16` and `psb`/`psb16` (large document) — one
  transparent "Panorama" layer plus the merged composite, RLE, ICC (resource
  1039) and XMP (resource 1060). PSD fails past 30000 px per side or 2 GB
  with a "use PSB" error. CLI, batch
  runner and desktop Create (8-bit there).
- Layered Photoshop document: `export-layers
  --layered-psd psd|psb` adds `layers.psd`/`.psb` to the layers bundle — one
  layer per source image ("img <id>", project order, bottom first), then
  patches and blend planes, each cropped to its pixels, Unicode names in
  `luni`, composite = the layers stacked with "over"; 8-bit with `--format
  png`, 16-bit with `tiff16`. Desktop Create writes it into the layers
  bundle when the main output is PSD/PSB and "Individual layers" is on.
- RGBA TIFFs (layer files, blend planes) declare their fourth sample as
  unassociated alpha (ExtraSamples = 2); before 2026-12-10 the tag was
  missing and readers showed them opaque.
- HDR: `tiff16f`, `tiff32f`, `exr`, `dng`
- JXL-compressed TIFF/DNG (TIFF tag 52546 / DNG 1.7; 16-bit unwrap + an 8-bit 3-plane contract) via the TIFF/DNG compression options
- Legacy compatibility: `qtvr.mov` (strict single-JPEG legacy subset; prefer `equirect.jpg`)

Metadata embedding:

- JPEG/TIFF/DNG/EXR/PNG/JP2/PSD: the XMP/GPano packet embeds under one unified
  metadata-presence gate (TIFF/DNG tag 700, EXR header attribute, PNG iTXt,
  JP2 uuid-box splice) — byte-identical output when no metadata is requested.
- Known deferred spots: JP2 XMP on desktop Batch (batch keeps per-format
  defaults by design), engine 8-bit png/png16 XMP arms.
- Outputs also carry the source camera's EXIF (not EXR), see
  `docs/output_formats.md`.

Profile tags:

- PNG: embeds `iCCP` when a profile is selected.
- JPEG: embeds ICC via `ICC_PROFILE` APP2 segments when a profile is selected.
- TIFF/DNG: embeds ICC via tag `34675` when a profile is selected.
- EXR: embeds chromaticities metadata.

Known limitations + workarounds:

- DNG output is a minimal linear HDR container (not full camera-raw DNG); prefer `exr` for VFX pipelines.
- PNG XMP rides the unified metadata gate (iTXt); for 360 viewers that only read JPEG/TIFF XMP, prefer JPEG/TIFF or run `panobella-cli output-metadata inject` post-export.

### Interop

PanoTools / PTGui / Hugin project interchange:

- Formats: `.pto`, `.pts` (treated as the same strict, subset-compatible line format)
- Supported subset is documented in `docs/interop_pto.md` and versioned in `docs/compatibility/compatibility_matrix.json`.
- Panobella project bridge currently preserves panorama output size/projection, filenames, basic pose (`y/p/r`), and control points. The strict parser accepts a wider image-token subset for validation and explicit rejection of unsupported syntax.

Behavior:

- Import/export rejects unsupported line kinds/tokens with a clear, line-numbered error.
- Export is intentionally minimal; downstream tools are expected to re-optimize advanced lens/pose parameters.

### Third-party validation harness

Validation is implemented as a CLI script:

- `panobella-cli validate --input <file-or-dir> [--expect-photosphere] [--expect-icc] --out report.json`
- Native `.panobella` and `.panobella-project` files receive project and seam-sidecar checks. Directory scans discover them according to `--recursive`.

Report schema:

- `ValidationReportV1` (stable JSON schema; paths are normalized to `/` separators)
- TIFF/DNG reports include container flavor (`classic` vs `big`) and strip/tile storage inspection details.

Repeatable checklist:

- `docs/compatibility/validation_checklist.md`

### Viewer/editor compatibility (high-level)

Typical consumers covered by the matrix + validation harness:

- Panobella Web Viewer bundle: expects equirectangular panoramas; uses embedded heading/orientation when present.
- Panobella Standalone Viewer: opens common raster outputs; reads XMP heading when present.
- External 360 viewers (Photo Sphere): require `GPano:ProjectionType=equirectangular` and correct dimension tags.
- Raster editors: `png`/`jpeg`/`tiff16` are the safest; HDR workflows should prefer `exr`/`tiff32f`.

### Desktop shell

The desktop app uses a single OS window. It shows the Picture window by default;
the older panels, with the Panorama Editor as a window inside the app
(`DECISIONS.md` ADR-0007/ADR-0008), can be chosen in Preferences. The Detail
Viewer is also a window inside the app. Shell-level compatibility expectations:

- The UI does not change project files or engine output (ADR-0004).
- The shell surfaces its tooling through the native menu (the Panobella menu:
  Job History / Diagnostics / External Tools / Hooks / Plugins & Adapters /
  Cache / Fix Output Metadata). The old panels have modal progress dialogs for
  align/optimize/create and a Simple/Advanced sidebar mode. Job cancel maps
  to the same `job_cancel` command the CLI/engine paths use.
- The browser-mock harness (`crates/panobella-tauri`, `?mode=browser-mock`)
  remains a frontend debugging aid only — not a supported runtime.
- Locales: `en` is authoritative; `es`/`fr` ship fully translated (extraction-sync + locale lint gates in CI).
