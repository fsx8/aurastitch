# Photometric

This page is about the old panels. The new window is described in [main_window.md](main_window.md). There, these settings are in Colour and tone, Blending and Seams.

App version: 0.1.0

Photometric settings control exposure matching, seam selection, blending, and related optimization knobs.

## Exposure compensation

- Off: keep original per-image exposure.
- On/Strong: match exposures across overlap regions.

For connected RAW sets in scalar mode, the automatic reference can move and the gain range
can widen up to Strong when the measured exposure spread would otherwise leave visible steps.
An explicit reference keeps the selected gain limits.

## Seam and blending

- Seam finding chooses which source contributes to each pixel.
- Blending smooths transitions across seams (e.g. multiband blending).
- Blend options and their defaults: `--blend feather|multiband|gradient` (default: multiband), `--multiband-levels` (default: auto), `--feather-radius <N>` (default: 0), `--exposure-fusion` (default: off), `--exposure-fusion-single` (requires `--exposure-fusion`): on non-bracketed projects, fuse each image with artificial darker/brighter copies at 0/−1/+1 EV (linear-light scale `2^EV`) to recover detail in shadows and highlights. The copies live only inside their parent image's blend weighting — seams/ownership never change — and the flag is inert on projects with bracket groups.
- Zero-overlap mode (`photometric.zero_overlap`; desktop blend choice "Zero overlap") forces a seam and hard-cuts the output at it (feather radius 0, no overlap blending).
- Gradient seam blending (`photometric.blend = "gradient"`; opt-in): after the hard seam cut, one smooth correction field per image removes the colour step across every seam. The image with the largest area keeps its colours, and corrections fade out away from the seams. It works for 8-bit in-memory renders and previews, on the CPU. Measurements and open work: `epics/GRADIENT_SEAM.md`.
- Seam solving knobs (optimum/graphcut seam mode):
  - `--seam-mincut-band <N>` (project `photometric.seam_mincut_band`; new projects use 8, 0 = off): graph-cut seam refinement after seam cleanup. It moves each seam to where the two sources agree, around objects that only one of them shows. `N` is the reach in solve pixels; two coarse passes before it count `N` in cells of 16 and 8 pixels, so 8 reaches about 200 solve pixels to either side.
  - `--seam-precision <P>` (project `photometric.seam_precision`; default -1 = half resolution for new projects and on the command line, 0 = full resolution): negative log2 downscale of the whole seam solve. Every solve stage runs at `full/2^(-P)` (with the multi-resolution pyramid extending coarser from that floor) and the label map is upscaled back to full resolution, so this is a quality/speed lever, not an output-size change. Must be ≤ 0.
  - `--seam-align off|on` (project `photometric.seam_align`; on for new projects, absent = off): where near and far objects share an overlap, only one of them can line up, and a seam across the other shows a step. This compares the two frames along each finished seam and bends both toward each other by half of the step, fading out within about 4 % of a frame's long side. Seams without a step, and places where nothing matches (moving objects, plain sky), stay as they are. It has no effect with exposure fusion, a local warp or per-pixel parallax planes, and layer exports are not bent.
  - `--seam-level off|on` (project `photometric.seam_level`; on for new projects, absent = off): one gain per photo cannot line up the skies of photos whose tone or light differs, which leaves a soft step. This solves one smooth gain per photo and colour channel over a coarse grid: at the seam it takes up the difference, away from it it fades out over about a fifth of a frame's long side. Smooth places such as sky decide; textured places, clipped white and places where the photos show different things have little or no say. It works with the multiband and feather blends and a seam, and has no effect with exposure fusion, a local warp, per-pixel parallax planes, the gradient blend or bracketed capture passes. Layer exports are not evened out.
  - `--seam-init greedy|watershed` (project `photometric.seam_init`, default `greedy`): initial labeling of the optimum seam solver. `watershed` seeds a deterministic marker-based watershed (markers = local cost minima with a fixed 5x5 window-prominence filter, plus constraint pins) over the same per-pixel data cost and grows basins with a cost-ordered priority queue instead of taking the cheapest image per pixel. Both feed the same ICM/cleanup/min-cut pipeline.

These are flags of `panobella-cli` without a subcommand (the `stitch` command takes only the exposure-fusion ones); they override the matching `photometric.*` project settings (`blend`, `multiband_levels`, `feather_radius`, `exposure_fusion`, `exposure_fusion_single`), which also apply to desktop exports.

**Motion deghosting** in Seam Placement defaults to **Automatic** for new desktop projects. It
steers seams around a region of disagreement by favoring one source that covers the whole
region. It needs at least three overlapping views to detect motion. Coverage, exclusion masks,
and painted seam constraints still govern which source may contribute. Existing projects keep
their saved setting. Use **Off** to disable the analysis or **Per-pixel** to use the earlier
deghosting controls. The command line equivalent is `panobella-cli --seam on --seam-mode graphcut --deghost auto`, without a subcommand.

**Align photos along seams** and **Even out brightness along seams** in the same place switch
`photometric.seam_align` and `photometric.seam_level`. Both need a seam finder and are on for new
projects.

## White balance

Project-level white balance can be nudged in Kelvin/Tint and optionally overridden per image group.

## Vignetting correction

`Automatic` estimates a radial correction for RAW sweeps with a wide verified exposure
range and no existing lens correction. It applies the fit only when the correction improves
overlap samples held out of the fit. Choose **Disabled** to keep the original lens falloff.

`--vignetting off|on|estimate` (project `optimize.vignetting`) enables the per-lens-group radial
vignetting solve: `log T(r) = b1·r² + b2·r⁴ [+ b3·r⁶]` over the transmission curve `T` (the
divisor applied to captured pixels), fitted from pairwise overlap samples. Shape regularizers keep ill-conditioned fits (fisheye annuli where no samples exist near
the center) sane while leaving well-conditioned fits essentially unchanged:

- `--vignetting-anchor-weight` (project `optimize.vignetting_anchor_weight`, default 64): pins
  `T(r_min) ≈ 1` at the smallest sampled normalized radius — the fisheye-safe "center is
  unvignetted" anchor; a no-op when samples already reach the center.
- `--vignetting-smoothness-weight` (default 0.01): second-derivative smoothness on a fixed
  8-point radius grid.
- `--vignetting-monotone-weight` (default 64): penalizes a transmission curve that rises toward
  the corners (physically impossible vignetting), via a deterministic hinge (max 3 re-solves).
- `--vignetting-endlimit` / `--vignetting-endlimit-weight` (default 0.25 / 64): floor the outer
  transmission, `T(1) ≥ endlimit`. `endlimit ≤ 0` disables the floor.

## Sampling

All radiometric sampling (overlap estimation, exposure compensation,
vignetting) uses one deterministic grid: the frame is divided
into as many square cells as the sample budget allows, and the pixel at each
cell's center is sampled (exposure and vignetting average a small window around
it). The points are carried through camera bearings and reprojected between
views — fisheye pixels outside the image
circle carry no direction and are skipped before any sample cap is spent.
Sample caps (`samples_per_edge`) are applied by stride thinning, never by
random selection, so two runs over the same inputs sample identically.

## Saturation exclusion

The exposure, vignetting and EMoR fits skip overlap samples with near-clipped
contributors. `--saturation-threshold` (project
`photometric.saturation_threshold`, default 0.999) compares RAW sensor values
after black-level subtraction to their sensor white level. Panobella carries
those flags through highlight recovery, demosaic, and resampling. Other inputs
use the working RGB threshold. Opt-in RAW HDR motion rejection uses the same
flags when deciding which observations can provide motion evidence.

RAW development also rolls off false magenta chroma when the green sensor channel reaches
its white level while both white-balanced red and blue remain higher. The optional highlight
recovery control separately estimates missing channel detail from neighboring samples.

## EMoR response fitting (opt-in)

`--photometric-response emor` (project `photometric.response = "emor"`) replaces the fixed
input decode with a **joint EMoR response + radiometric fit** (see `epics/EMOR_FITTING.md`): one deterministic Levenberg–Marquardt least-squares over overlap samples
(the same grid sampler, on raw normalized pixel values) fitting

- the EMoR inverse-response coefficients (mean curve + up to 5 PCA basis vectors; default 3;
  the tables come from the Columbia CAVE lab, are not included, and are read
  from `PANOBELLA_EMOR_DIR`; see `docs/reference/third_party_notices.md`),
- per-image exposure (log EV; the reference image is pinned at exactly 0 — the gauge),
- per-image white balance and flare (solver-supported, default off; flare is a per-image
  additive offset in raw pixel space applied before the curve inverse), and
- per-lens-group vignetting coefficients (when `--vignetting estimate` and lens groups exist),
  with the same shape regularizers as the standalone solve.

On success the inputs are linearized through the fitted curve (the existing
`ResponseCurveAssetV1` decode path — the fitted response is a 256-sample asset with
`fitted_emor` provenance) and the fitted exposure/WB corrections replace the exposure-stage
gains, so seams and blends inherit a response-corrected, exposure-consistent set. The fit is
cached (`response_fit:v1`) and the response mode is part of the exposure cache key. Degenerate
inputs (too few samples, single image, fully saturated overlaps) warn and fall back to the
exposure-only path. The default `srgb` keeps today's fixed sRGB decode byte-identical.

Known limits: the response is global rather than per camera group; flare and the
response curve can trade against each other on small-overlap sets, which is why flare is an
opt-in solver flag; a real-photo acceptance dataset is still open.
