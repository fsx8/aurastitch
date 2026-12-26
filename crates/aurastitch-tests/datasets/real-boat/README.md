# real-boat

Canonical rotation-model panorama test set sourced from the OpenCV project.

## Source

- Images: `boat1.jpg` ... `boat6.jpg`
- Origin: `opencv/opencv_extra` repository, `testdata/stitching/` directory, `4.x` branch.
- URL: https://github.com/opencv/opencv_extra/tree/4.x/testdata/stitching
- Retrieved: 2026-08-06.

These six images are the de-facto standard benchmark for image-stitching research
and are used across the panorama-stitching literature, the OpenCV
`stitching_detailed` sample, and countless tutorials. Each is a real handheld
photograph (Canon EOS 40D) with substantial overlap between neighbors, intended
to be stitched into a single cylindrical/spherical panorama.

## License / provenance

`opencv_extra` is the official extra-data repository for the OpenCV library and
is governed under the same license as OpenCV (Apache License 2.0). The
`testdata/stitching` images are universally redistributed as test fixtures for
stitching benchmarks. No per-image license is bundled with the upstream data;
attribution is given here to the OpenCV project. If you require a per-image
license statement, consult the upstream repository.

## Modifications

The images in this directory were downscaled from their original 3888x2592
resolution to a maximum dimension of 768 pixels (JPEG, quality 80) to keep the
repository small while retaining realistic texture/feature content. EXIF
metadata is preserved where present. The original, full-resolution images are
available at the upstream URL above.

## Expected use

Driven by the `RealPhotoStitch` regression pipeline
(`cargo run -p aurastitch-tests -- --dataset real-boat`):
the real alignment -> bundle adjustment path runs on these photos and the run
is gated on alignment success, matched-pair count, BA convergence, mean
reprojection error, and a non-degenerate auto-framing crop. The render is also compared with
a reviewed baseline.
