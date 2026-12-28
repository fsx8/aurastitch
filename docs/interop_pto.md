# PanoTools Interop: PTO/PTS

## PTGui project write-back (`export-ptgui`)

`panobella-cli export-ptgui --project p.panobella.json --out p.pts
[--panorama-file pano.tif]` writes an aligned project as a PTGui 12 project
(JSON schema v33, `com.ptgui.project`) that PTGui opens as optimized:

- per-image yaw/pitch/roll from the camera solution with the editor's global
  rotation applied (the `import-ptgui-poses` convention, inverted);
- one PTGui lens per distinct focal length and image size (rectilinear lens,
  focal in mm on a full-frame diagonal);
- control points (V1) as `[image, 0, x, y]` endpoints, rounded to whole
  pixels (PTGui 12 refuses fractional coordinates);
- panorama projection (rectilinear, cylindrical, equirectangular), field of
  view and the editor crop as `outputcrop`; output file format from
  `output.format`; seam finding on/off.

Radial `k1`/`k2` become PTGui `a`/`b`/`c`, source masks become PTGui mask assets, and a manual white balance becomes a temperature per image. Not written: `k3` and tangential distortion, camera translations, view offsets, exposure (PTGui optimizes it) and white-balance tint. PTGui 12.27 `-stitchnogui` stitched exports of eight real sets (JPEG, TIFF and DNG sources) at exactly Panobella's output size, and a set with pitched cameras was checked by eye.

## Legacy line formats

Panobella supports a strict, minimum-viable subset of the PanoTools / PTGui / Hugin interchange formats.

- `.pto` and `.pts` are treated as the same subset-compatible line format.

## Supported Subset

Strict parser / validator subset:

- Panorama line: `p` with tokens:
  - `w` (width), `h` (height)
  - `f` (projection code)
  - `v` (horizontal FOV, degrees)
- Image lines: `i` with tokens:
  - `w`, `h` (image dimensions)
  - `f` (lens projection code)
  - `v` (image FOV, degrees)
  - `y` / `p` / `r` (yaw/pitch/roll, degrees)
  - `n"..."` (filename)
- Control points: `c` with tokens:
  - `n`, `N` (image indices)
  - `x`, `y`, `X`, `Y` (pixel coordinates)
  - optional `t` (type)

Other line kinds and tokens are rejected with a clear, line-numbered error.

Panobella project bridge subset (`panobella-cli export-pto` / `panobella-cli import-pto`):

- Panorama line: preserves `w`, `h`, `f`, `v`
- Image lines:
  - export always preserves `n`, `y`, `p`, `r`
  - export also writes `w`/`h` when the source image file is available on disk
  - import preserves `n`, `y`, `p`, `r` into the Panobella project
  - import records an audit note when `w`/`h`/`f`/`v` are present because per-image lens geometry is not yet fully mapped into the Panobella project schema
- Control points: preserved as above

## `.pts`-shaped JSON (library module)

PTGui can also save projects as JSON instead of the line format. The `interop::pts_json` module
(`panobella-core/src/interop/pts_json.rs`) parses and round-trips such `.pts`-shaped JSON documents
in a schema-pinned way:

- requires a `$schema` of the form `https://www.ptgui.com/schemas/project_v<NN>.schema.json`; schema versions newer than the supported current version are rejected,
- requires the `contenttype` marker (`com.ptgui.project` / `com.ptgui.project_pro`),
- unknown fields are preserved on round-trip.

The CLI `panobella-cli pto --input <file> [--fields]` validates + inspects a
`.pts`-shaped JSON file through this module (envelope, content type, schema
version, field inventory). `export-ptgui` writes such files and `import-ptgui-poses` reads their geometry; the `export-pto`/`import-pto` commands go through the
strict-subset `.pto` line format described above.

## Compatibility Matrix (interop subset)

- Projections:
  - supported: integer `f` codes are preserved (no semantic validation yet)
- Lens models:
   - supported: `f` + `v` (projection code + FOV)
   - not yet supported: full distortion models (`a/b/c/d/e`, `k*`, etc)
- Control points:
  - supported: basic point pairs as above
  - not yet supported: advanced weighting/optimizer flags

## Limitations

- This is not a full-fidelity PTGui/Hugin import/export.
- Panobella does not currently map every `.pto` parameter into the Panobella project schema.
- Unsupported tokens are rejected by the strict parser instead of being silently accepted.
- Parsed-but-not-fully-mapped image geometry tokens are called out during import; keep the original `.pto/.pts` files as the source of truth if you rely on advanced features.

## Version notes

This subset is intended to stay compatible with common modern tools. The release-scoped compatibility matrix
records the exact subset contract for each app version:

- `docs/compatibility/compatibility_matrix.json`
