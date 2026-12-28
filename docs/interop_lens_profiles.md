# Lens Profile Interop

Panobella supports **reusable lens profiles** that can be embedded in a project and applied to lens groups.

## Panobella exchange format

- File: `*.panobella-lens-profile.json`
- Schema: `LensProfileExchangeFileV1` (versioned)
- Purpose: portable, migration-safe sharing of calibrated lens defaults.

Notes:

- Exchange files are versioned independently from project files.
- Panobella stores *render-affecting* fields (intrinsics/distortion + optional vignetting/CA) and keeps extra metadata minimal.

## OpenCV calibration JSON import/export

Panobella can import/export a subset of OpenCV camera calibration JSON.

Supported mapping:

- `camera_matrix` (`K`):
  - `fx = K[0][0]`
  - `fy = K[1][1]`
  - `cx = K[0][2]`
  - `cy = K[1][2]`
- `dist_coeffs` (`D`): Panobella uses the first five coefficients as:
  - `k1 = D[0]`
  - `k2 = D[1]`
  - `p1 = D[2]`
  - `p2 = D[3]`
  - `k3 = D[4]`

Compatibility matrix:

- Lens model: OpenCV pinhole + radtan only (`PinholeRadtan`).
- Distortion coefficients: only `k1,k2,k3,p1,p2` are preserved.
- Extra OpenCV coefficients (`k4+`, thin-prism, tilted sensor) are ignored.
- Photometric models: OpenCV import/export does not include vignetting or chromatic aberration.

## Determinism notes

- Applying a lens profile **copies** values into `project.lens_groups`.
- `project.lens_profile_bindings` tracks which profile was applied (and whether it is locked) without affecting render determinism.

## Privacy notes

- When exporting to the Panobella exchange format, Panobella strips any local `source.path` fields so exchange files are safe to share.
