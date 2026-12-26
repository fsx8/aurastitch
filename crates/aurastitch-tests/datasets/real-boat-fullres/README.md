# real-boat-fullres

Full-resolution version of `real-boat`: the same six handheld photographs
(Canon EOS 40D), NOT downscaled — each 3888x2592 (10.1 MP). This is the
fixture for full-resolution behavior: detection at `max_dimension`
2048 (2x downscale), full-res control-point coordinates, the render pipeline's
focal sweep on full-res tracks, and end-to-end wall-clock/quality at real
capture scale.

It exists because the 768px `real-boat` gate hid a full-res-only BA failure:
the render pipeline's V1 focal sweep silently evaluated every grid point at
the frozen lens-default focal (0.8*max), pinning the re-solve at 13.7px
reprojection while align reported 1.77px. The 768px set converged acceptably
either way and never noticed.

## Source

- Images: `boat1.jpg` ... `boat6.jpg`
- Origin: `opencv/opencv_extra` repository, `testdata/stitching/` directory,
  `4.x` branch (same upstream as the downscaled `real-boat` set).
- URL: https://github.com/opencv/opencv_extra/tree/4.x/testdata/stitching
- Retrieved: 2026-09-13.

## License / provenance

`opencv_extra` is the official extra-data repository for the OpenCV library
and is governed under the same license as OpenCV (Apache License 2.0). The
`testdata/stitching` images are universally redistributed as test fixtures for
stitching benchmarks. Attribution is given here to the OpenCV project.

## Modifications

None — these are the upstream originals (JPEG, EXIF preserved: Canon EOS 40D,
Adobe Photoshop Lightroom 3.4).

## Expected use

Drives the `RealPhotoStitch` gate at full resolution (env-gated because a run
costs ~10s):

```bash
# Pure-Rust ORB, canonical baseline panorama.png
cargo run -p aurastitch-tests --release -- --dataset real-boat-fullres --max-mean-reprojection 5
```

At full resolution the pure-Rust ORB sits at 1.77px, and the historical
full-res failure mode (frozen-focal sweep) produced 13.7px: the 5px gate
catches it with margin. `native_detail.json` next to the baseline guards the
full-size panorama against blur, which the reduced baseline image hides.

Gated additionally by the CLI stitch test
(`crates/aurastitch-cli/tests/stitch_fullres_cli_tests.rs`, also behind
`AURASTITCH_RUN_DATASETS=1`), which asserts the end-to-end stitch succeeds,
reuses the persisted camera solution at export, and emits a sane panorama.
