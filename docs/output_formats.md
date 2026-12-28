# Output Formats

AuraStitch supports a small, production-focused output matrix. The CLI
`--output-format` / SDK / batch surfaces enumerate:
`png|png16|jpg|tiff16|tiff16f|tiff32f|exr|dng|jxl|jxl16|jp2|psd|psd16|psb|psb16`.

## Standard (LDR)

- `png` (8-bit RGBA)
- `png16` (16-bit RGBA; native rgb16 render route, no intermediate quantization)
- `jpg` / `jpeg` (8-bit RGB)
- `tiff16` (16-bit RGB; BigTIFF supported via `--bigtiff auto|on|off`)
- `jp2` (JPEG 2000, lossless 5/3, always-on via the vendored `openjpeg-sys`; XMP via a deterministic uuid-box splice)
- `jxl` / `jxl16` (JPEG XL; 16-bit via the native rgb16 route). **Encode
  requires the optional `jxl-encode` feature** (system libjxl >= 0.12; lossless,
  effort 7, no XYB; byte identity per libjxl version). Feature-off builds error
  with an actionable message instead of silently re-encoding.

8-bit outputs quantize through the shared dither hook:
`--dither off|ordered|floyd-steinberg` (project `output.dither`; `off` is the
default and byte-identical to the historical behavior; `ordered` = 8x8 Bayer
with full-output phase on quality-render tiles, `floyd-steinberg` serpentine).

Compression:

- TIFF/DNG default to `zip`/Deflate for deterministic lossless output.
- Supported lossless TIFF compression modes: `zip` (`deflate` alias), `lzw`, `none`, plus the JXL advanced mode below.
- `jxl` is an optional advanced mode with a clear fallback error when the current build lacks support.
- JXL-in-TIFF/DNG (TIFF compression tag 52546 / DNG 1.7 tags; bare-codestream
  strips via the verified libjxl 16-bit container unwrap) covers both 16-bit
  and an 8-bit 3-plane RGB8 contract; requires the `jxl-encode` feature.

## HDR (float)

- `exr` (32-bit float RGB)
- `tiff16f` (16-bit float RGB; BigTIFF supported via `--bigtiff auto|on|off`)
- `tiff32f` (32-bit float RGB; BigTIFF supported via `--bigtiff auto|on|off`)
- `dng` (Linear DNG-style TIFF container; `--hdr-sample-format float32|float16`)

Notes:

- HDR float exports are written scene-linear (working space: linear-sRGB / Rec.709 primaries).
- Preview/view transforms (tone mapping, OCIO display/view) are not baked into HDR exports.
- Half-float TIFF/DNG exports do not auto-scale exposure; values are stored scene-linear and clamped to the finite half-float range (`+/-65504`) when needed.
- EXR compression is selectable via `--exr-compression zip|piz|dwaa|htj2k256|rle|none`; default is `zip`.

Compatibility notes:

- `tiff16` / `tiff16f` / `tiff32f`: best fit for general raster editors and lossless interchange.
- `dng`: intended for AuraStitch round-trip and linear HDR interchange; it is intentionally minimal, not a full camera-raw DNG.
- `dng`: writes deterministic identification and linear-color tags (`DNGVersion`, `UniqueCameraModel`, `CalibrationIlluminant1`, `ColorMatrix1`, `AsShotNeutral`) for safer interchange, but it remains a linear HDR container rather than a camera-raw DNG. The 13.4-style f16 `BaselineExposure` auto policy applies on f16 DNGs.
- `exr`: preferred for very large HDR outputs and compositor/VFX pipelines.

## Embedded XMP / GPano metadata

Under one unified metadata-presence gate (byte-identical output when no
metadata is requested), the XMP/GPano packet (GPS + `GPSImgDirection`,
GPano projection/cropped/full-pano sizes, `InitialViewHeadingDegrees`,
corrected partial-pano heuristics) embeds on:

- TIFF/DNG (tag 700)
- EXR (header attribute)
- PNG (iTXt)
- JPEG (Photo Sphere / GPano XMP, as before)
- JP2 (uuid-box splice between `jp2h` and `jp2c`)

Desktop Create embeds XMP in every XMP-capable format under the same gate
(no-metadata output stays byte-identical). Known deferred spots: JP2 XMP on
desktop Batch (batch keeps per-format defaults by design), engine 8-bit
png/png16 XMP arms.

## Source camera EXIF

Outputs carry the source camera's EXIF, taken from the first
source image with EXIF (`export/exif.rs`, `aurastitch_engine::embed_output_exif`):
IFD0 `Make`, `Model`, `Software`, resolution (`metadata.resolution_ppi`,
default 300 ppi); an EXIF IFD with `FNumber`, ISO, `ExifVersion` 0230,
`DateTimeOriginal`/`DateTimeDigitized` (+ `OffsetTimeOriginal` when known);
and a GPS IFD from the project location (same `use_source_gps` flag as the
XMP). It is embedded after encoding, without touching pixel data: JPEG as an
`Exif` APP1 after SOI/JFIF, PNG as an `eXIf` chunk before `IDAT`, classic
TIFF, BigTIFF and DNG by appending the IFDs and an extended IFD0 copy
(BigTIFF with 8-byte offsets and LONG8 sub-IFD pointers), PSD/PSB as image
resource 1058 appended to the resources section, JPEG XL as an `Exif` box
after `ftyp` (a bare codestream is wrapped into the container form, its bytes
unchanged), and JPEG 2000 as a `uuid` box (`JpgTiffExif->JP2`, the form
ExifTool writes) after `jp2h`. EXR outputs are left as written. CLI `export`, desktop Create, the batch runner and
the headless engine (its reported output hash covers the EXIF) embed it;
`metadata.copy_source_exif = false` turns it off. Sources without EXIF
(synthetic inputs) leave outputs byte-identical. Not written: GPS
date/time/satellites (the project stores only a position).

## Layered Workflows

Primary layered deliverable is folder-based layers via `aurastitch-cli export-layers`:

- per-input warped layers (RGB + alpha)
- optional patch layers
- `manifest.json` describing render/editor settings and deterministic pixel hashes (for round-trip)
- optional `masks/` folder with copied user masks (listed in the manifest)

Round-trip reimport is supported via `aurastitch-cli layers-reimport`:

- detects modified layer assets using the manifest pixel hashes
- ingests edited layers as non-destructive patches (`PatchSource::ExternalLayer`)
- optionally updates masks by ingesting modified exported masks

## PSD and PSB

- `--format psd|psd16|psb|psb16` writes the panorama as a Photoshop document with
  one transparent layer and the merged picture. PSD stops at 30000 px per side and
  2 GB; use PSB above that.
- `export-layers --layered-psd psd|psb` adds a layered document to the exported
  folder: one layer per photo, then patches and blend planes.
- A script can also assemble the exported folder in Photoshop: generate it with `aurastitch-cli layers-bridge-photoshop`, then run it inside Photoshop.

Compatibility notes:

- Best supported bridge target today is `export-layers --format png --layers-mode rgba` (embedded alpha).
- Separate alpha files (`--layers-mode rgb+alpha`) can be round-tripped back into AuraStitch via `layers-reimport`.

## Stereo Panoramas

When `project.stereo.enabled=true`, `aurastitch-cli export` supports three stereoscopic packaging layouts:

- `separate` (default): write `<stem>_L.<ext>` and `<stem>_R.<ext>`.
- `sbs`: side-by-side combined image written to `--out` (left eye on the left, right eye on the right).
- `ou`: over-under combined image written to `--out` (left eye on top, right eye on bottom).

Determinism:

- Naming is deterministic from `--out` and the chosen layout.
- A `stereo_export.json` manifest is written next to the outputs to make consumers/layout detection explicit.

Viewer support:

- `aurastitch-cli export-web` (viewer bundle) exports a mono `assets/panorama.jpg` plus stereo per-eye assets
  (`assets/panorama_L.jpg` / `assets/panorama_R.jpg`) and includes a `stereo` block in `config.json`.
- `aurastitch-wgpu-preview preview` can open `stereo_export.json`, separate L/R files, or combined SBS/OU.
  In `--layout auto`, it also detects combined exports from a neighboring `stereo_export.json` or common filename hints such as `_sbs` / `_ou`.

Compatibility matrix (expected consumers):

- Release-scoped compatibility details: `docs/compatibility/compatibility_matrix.md`

- `separate`: AuraStitch viewers and tooling that accepts a left/right pair.
- `sbs`: common VR players and platforms that accept "Side-by-side" equirectangular stereo.
- `ou`: common VR players and platforms that accept "Over-under" (top/bottom) equirectangular stereo.

Known limitations:

- The web viewer's stereo preview currently supports equirect stereo sources; cubemap stereo is not exported.
- Hotspots and deep-zoom streaming are mono-first; stereo preview renders from the per-eye equirect assets.

## Metadata Repair / Injection

AuraStitch can repair metadata on already-rendered JPEG and TIFF outputs without re-stitching:

- `aurastitch-cli output-metadata inject` writes Photo Sphere / GPano XMP into an existing file.
- `aurastitch-cli output-metadata repair` fixes heading, GPS, and orientation tags on one file.
- `aurastitch-cli output-metadata batch-repair` applies the same repair plan to a folder and verifies the read-back.
- `aurastitch-cli output-metadata verify` prints the supported metadata subset as JSON.

Compatibility / viewer expectations:

- External 360 viewers typically recognize Photo Sphere metadata only when `GPano:ProjectionType=equirectangular` and the full/cropped pano dimensions match the actual image size.
- AuraStitch's bundled web viewer uses `metadata.heading_deg` as the default yaw when no explicit scene initial view is present, and it can fall back to embedded JPEG/TIFF XMP heading metadata when scene JSON metadata is absent.
- Metadata repair only updates AuraStitch's supported subset (GPS, heading, pitch, roll, and core GPano tags); unrelated JPEG/TIFF metadata is preserved.
- Repeated metadata repairs create numbered sibling backups (`.bak`, `.bak.1`, ...) instead of overwriting the first rollback copy.

## Standalone Viewer App

Supported standalone viewer inputs:

- Local equirect panorama rasters: `.jpg`, `.jpeg`, `.tif`, `.tiff`, `.png`.
- AuraStitch viewer bundle folders that contain `tour.json` or `config.json`.
- Direct viewer/deep-zoom manifest JSON paths, including `tour.json`, `config.json`, `manifest.json`, and schema-compatible `*.json` viewer manifests.

Viewer behavior and limitations:

- Drag-to-look, zoom, fullscreen, and reset are available in the standalone desktop viewer.
- Initial yaw/pitch/roll uses scene metadata when present; for raw raster inputs, embedded JPEG/TIFF XMP heading/orientation is read before launch when available.
- Deep-zoom manifests and viewer bundles stream tiles from local disk and respect the viewer tile-cache budget; raw rasters load as single full-resolution images.
- Tour authoring is still handled by export/publish workflows rather than the standalone viewer itself.

## Legacy QTVR `.mov`

AuraStitch can optionally write a legacy QuickTime `.mov` intended for QTVR-era workflows.

- The current implementation is a strict, deterministic subset: a single JPEG sample in a QuickTime movie container.
- Preferred modern output is still `equirect.jpg` (Photo Sphere / GPano XMP); treat QTVR as compatibility-only.
- Desktop UI: Advanced Create can also write legacy `.qtvr.mov` / `.equirect.jpg` sidecars when the current output is spherical 2:1.
- CLI:
  - `aurastitch-cli export360 --qtvr ...` writes `qtvr.mov` alongside `equirect.jpg`.
  - `aurastitch-cli qtvr-convert --input in.mov --out-dir out --mode equirect|cubemap|both` converts/extracts deterministically.
