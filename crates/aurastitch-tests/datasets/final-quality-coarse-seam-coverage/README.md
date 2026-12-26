# Coarse seam coverage

Two bright 256×256 synthetic sources overlap on a 128×64 spherical canvas. A diagonal mask on source 1 sets both red and green; red exclusion takes precedence. The graph-cut seam uses precision −3 and zero-overlap rendering. The committed PPM baseline belongs to the final-quality dataset suite.

The gate requires the mask to change ownership, and requires the full-resolution label map to vary within at least one 8×8 coarse block. It compares the rendered alpha against a seam-off render with the same masks: at least 1,000 reference pixels must be covered and none may become uncovered. A deliberately degraded control rebuilds the map from each block's top-left label and must produce at least one uncovered reference pixel. This is a non-vacuity control, not a reconstruction of the original solver's exact coarse map. The baseline SSIM threshold is 0.995.

Current fixture: 2,254 reference pixels, 771 within-block label differences, 1,250 mask-affected labels, 286 uncovered pixels in the degraded control, and zero uncovered pixels in the repaired render. The test runs CPU-only; GPU and wide-output coverage are exercised separately in the core renderer tests.

Run:

```sh
cargo run -p aurastitch-tests -- --dataset final-quality-coarse-seam-coverage
AURASTITCH_RUN_DATASETS=1 cargo test -p aurastitch-tests --bin aurastitch-tests final_quality_datasets_match_ssim_threshold
```
