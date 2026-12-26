# seam-constraints-2

Golden dataset for painted hard seam constraints through the render path (ADR-0032).

## Fixture

- Inputs + control points + rig: byte-identical copies of the proven
  `rig-preview-2x2` synthetic fixture (its own gate covers the alignment).
- `photometric.seam = "on"`, `seam_mode = "graphcut"` (the optimum finder —
  the only mode that honors constraints).
- `assets/seam_constraints_128x64_100e6b1d80e38255ea91f830a1027761aa9c9e6408417aa7a6abfb65ce6847fc.png`: constraint sidecar pinning the vertical band
  x in [56, 72) of the 128x64 base canvas to
  image index 2 (pin code 3: value = label + 1, 0 = free).

## Gate

`seam_constraints.json` marks the dataset for the `SeamConstraints` pipeline:

1. Render stability: the preview matches
   `baseline/seam_constraints/seam-constraints-2/panorama.png` by SSIM (pixels change
   when a user constrains — the dataset exists to pin that change down).
2. Pin respect: every non-zero pin maps to a seam label equal to
   `pin - 1` in the solved `SeamMap` through the render path.
3. Alignment metrics match `baseline/seam_constraints/seam-constraints-2/metrics.json`
   (constraint edits must never disturb the camera solution).

## Refresh baselines

    cargo run -p aurastitch-tests -- --dataset seam-constraints-2 --update-baseline
