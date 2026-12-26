# Gradient-domain seam blend

`photometric.blend = "gradient"` (`--blend gradient`) cuts hard at the seam and
then removes the colour step with one smooth correction field per image. The
code and its design notes are in `aurastitch-core/src/blend/gradient.rs`.

It works for in-memory 8-bit renders and previews, on the CPU, and is opt-in.

## How it works

- The seam map decides which image owns each pixel; there is no crossfade.
- For every pair of pixels across a seam, the corrected colours should agree.
  Away from seams the field is smooth and fades to zero within a quarter of
  the short side of the solve grid. The image with the largest area is the
  reference and keeps its colours.
- The solve runs coarse to fine with a fixed order, so it is deterministic.
- Where the owner has no valid sample, the lowest-numbered image that covers
  the pixel supplies it.
- In dark areas the correction is scaled down so that no channel is pushed
  below zero.

## Measured on `real-boat` (2149x521)

| | hard cut | multiband with seams | gradient |
|---|---|---|---|
| mean difference across seams | 2.92 | 2.74 | **1.75** |
| 95th percentile | 13.0 | 13.0 | **7.7** |
| maximum | 119.7 | 108.3 | **101.3** |
| render time | 3.6 s | 4.3 s | 5.3 s |

Multiband stays the default until the work below is done.

## Open

1. **Tiled renders.** Stream the composite through `aurastitch-storage`, solve
   on a reduced grid and apply per tile, for 16-bit and out-of-core output.
   Check: kill and resume gives identical bytes, and memory follows the tile
   budget.
2. **GPU.** Port the solver and the application. Keep the CPU as the
   reference, use a fixed update order and compare both.
3. **Finer correction near seams.** A local mismatch still dents about three
   grid cells next to the seam. Corrections that follow the seam contour would
   avoid that.
4. **A regression dataset** with exposure drift, then decide about the
   default.

The existing `zero_overlap` blend is a plain hard cut and keeps its name.
