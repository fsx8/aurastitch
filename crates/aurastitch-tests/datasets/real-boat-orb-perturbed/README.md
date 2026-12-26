# real-boat-orb-perturbed

Second-opinion differential gate for bundle adjustment (ADR-0034).

## Why this dataset exists

The retired OpenCV build (ADR-0034) carried a second, differently-shaped
feature distribution (AKAZE) into bundle adjustment. That differential signal
once caught a real solver bug (2026-10-01 fullres focal-sweep boundary pin ->
ADR-0009's rescue pass) while the ORB solve stayed byte-identical — i.e. the
keystone ORB gates alone cannot detect a defect that only manifests under a
different keypoint distribution.

This dataset runs the SAME `real-boat` capture (OpenCV `boat1..6.jpg`, see
`datasets/real-boat/README.md` for provenance/license) through the identical
quality-lab pipeline with a materially perturbed pure-Rust ORB
`FeatureConfig`:

| Field | Keystone default | This gate |
| --- | --- | --- |
| `pyramid_levels` | 3 | 5 |
| `scale_factor` | 1.5 | 1.2 |
| `target_keypoints` | 2000 | 4000 |
| `min_response` | 5.0 (FAST threshold 20) | 25.0 (FAST threshold 80, clamp max) |
| `seed` | 42 | 7 (different BRIEF sampling pattern) |

Gates (see `quality_lab.json`):

- alignment success, BA convergence, and mean reprojection < the runner's
  `--max-mean-reprojection` (10 px, the keystone bar);
- `ssim_reference`: the rendered panorama must reach mean tiled SSIM >= 0.75
  against the canonical `real-boat` baseline, compared at 1/8 downscale over
  the center-cropped intersection — a deliberately loose gross-geometry
  sanity check (micro-shifts between two correct-but-different camera solves
  wash out; a wrong-geometry panorama craters), not a pixel gate;
- its own reviewed baseline (`baseline/real_photo/real-boat-orb-perturbed/`)
  at the standard 0.99 floor guards this variant against drift.

Runs in the default build (pure-Rust ORB) and is wired into the every-push
`real-photo-gates` CI job.
