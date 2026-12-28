# Command line

The command line tool is called `aurastitch-cli`. This page lists the common
tasks. `aurastitch-cli --help` and `aurastitch-cli <command> --help` list every
option.

- [Build it](#build-it)
- [Stitch a set of photos](#stitch-a-set-of-photos)
- [Render with your own settings](#render-with-your-own-settings)
- [Control points](#control-points)
- [Masks](#masks)
- [Fisheye and very wide lenses](#fisheye-and-very-wide-lenses)
- [Bracketed exposures](#bracketed-exposures)
- [GPU](#gpu)
- [Exports](#exports)
- [Other programs](#other-programs)
- [Automation](#automation)
- [Publish to the web](#publish-to-the-web)
- [Developer tools](#developer-tools)

## Build it

You need Rust and a C compiler. In a clone of the repository:

```bash
cargo build -p aurastitch-cli --release
export PATH="$PWD/target/release:$PATH"
aurastitch-cli --help
```

Use a release build for real photos. A debug build is many times slower.

`--release --features gpu` adds [GPU support](#gpu). JPEG XL output needs
`--features jxl-encode` and the system library libjxl 0.12 or newer, see
[output formats](output_formats.md).

## Stitch a set of photos

One command aligns the photos, chooses the projection and the crop, and renders:

```bash
aurastitch-cli stitch -i crates/aurastitch-tests/datasets/real-boat/*.jpg --out boat.png
```

It also writes a project file next to the picture (`boat.aurastitch.json`), so
that you can change settings and render again without a new alignment.

The same in two steps:

```bash
aurastitch-cli align -i crates/aurastitch-tests/datasets/real-boat/*.jpg -o boat.json
aurastitch-cli export --project boat.json --out boat.png --format png
```

Useful options of `stitch` and `align`:

| Option | What it does |
| --- | --- |
| `--preset fast`, `balanced`, `accurate` | How much work goes into the alignment. |
| `--level-from-lines` | Level the horizon from straight lines in the photos when the camera did not store its tilt. |
| `--no-auto-level` | Keep the horizon as it was solved. |
| `--lens-kind fisheye-equidistant` | The photos come from a fisheye lens. See also `--lens-circle` and `--lens-fov-deg`. |
| `--template template.json` | Start from the settings of a template. |
| `--raw-nr`, `--raw-ca`, `--raw-highlight-recovery` | Noise, colour fringes and clipped highlights of RAW files. |

`stitch --format` and `export --format` take `png`, `png16`, `jpg`, `tiff16`,
`tiff16f`, `tiff32f`, `exr`, `dng`, `jxl`, `jxl16`, `jp2`, `psd`, `psd16`, `psb`
and `psb16`. See [output formats](output_formats.md).

## Render with your own settings

Without a subcommand the tool also aligns and renders, and every stage has its
own options. With `--final-render` you give the size of the output:

```bash
aurastitch-cli \
  --input a.png b.png \
  --control-points cps.json \
  --final-render --final-render-profile quality \
  --final-width 4096 --final-height 2048 \
  --output pano.png
```

There are two render profiles:

- `quality` (default): evens out the exposure, finds seams, and blends in
  several frequency bands.
- `baseline`: a minimal renderer for debugging and quick tests.

The most important options of the `quality` profile:

```bash
# Exposure
--exposure-comp off|on|strong   # default: on
--exposure-mode scalar|rgb      # default: scalar

# Seams
--seam off|on                   # default: on (off = blend the whole overlap)
--seam-mode simple|graphcut     # default: graphcut
--seam-mincut-band N            # default: 8 (move each seam to where both photos agree; 0 = off)
--seam-precision P              # default: -1 = solve at half resolution (0 = full; must be <= 0)
--seam-align off|on             # default: on (bend neighbouring photos toward each other where near and far objects leave a step)
--seam-level off|on             # default: on (even out brightness and colour differences between neighbouring photos along the seams)
--seam-init greedy|watershed    # default: greedy

# Moving objects
--deghost off|on|auto           # default: auto

# Blending
--blend feather|multiband|gradient  # default: multiband (gradient: 8-bit, in memory, CPU only)
--multiband-levels N            # default: auto
--feather-radius N              # default: 0 (extra soft edge in px)
--exposure-fusion               # default: off (prefer the best exposed photo at each point)
--exposure-fusion-algorithm default|ptgui12  # default: default
--tile-size T                   # default: 1024 (512 for small outputs)

# Output
--output-format png|png16|jpg|tiff16|tiff16f|tiff32f|exr|dng|jxl|jxl16|jp2|psd|psd16|psb|psb16  # default: png
--colorspace srgb|linear        # default: srgb

# GPU
--gpu off|prefer                # default: off (on and auto mean prefer; device:<id> picks a GPU)
```

The [photometric page of the cookbook](cookbook/photometric.md) explains the
exposure, seam and blend settings in more detail.

The `quality` profile also writes two debug files next to the output:
`<name>.gains.json` with the solved exposures, and `<name>.seam.png` with the
photo that was used for each pixel, in false colours.

Add `--write-project project.json` to save the photos and all settings of the
call as a project file:

```bash
aurastitch-cli --input a.png b.png --output out.png --write-project project.json
```

## Control points

Alignment finds matching points on its own. To give your own, write them to a
JSON file. Two forms work.

Version 1 lists pairs:

```json
{
  "version": 1,
  "points": [
    {
      "image_i": 0,
      "image_j": 1,
      "point_i": [606.0, 165.0],
      "point_j": [379.5, 171.0]
    }
  ]
}
```

Version 2 links points, so that one feature can span several photos:

```json
{
  "version": 2,
  "points": [
    { "id": "a", "imageId": 0, "x": 606.0, "y": 165.0, "linkedTo": "b" },
    { "id": "b", "imageId": 1, "x": 379.5, "y": 171.0 }
  ]
}
```

The examples show one pair each. A real file needs at least two pairs, and more
give a better result.

```bash
aurastitch-cli --input a.png b.png --output out.png --control-points cps.json
```

### Another solver

The camera poses come from our own bundle adjustment (`--ba-backend inproc`). An
external program can do that step instead: it reads the observations as JSON on
standard input and writes the result to standard output.

```bash
--ba-backend external --ba-cmd /path/to/ba-binary --flag1 --flag2
```

`aurastitch-ba-proto` in `crates/aurastitch-core` is a small example of such a
program. It shows the JSON format (`ObservationsV1` in, `BundleResultV1` out) and
does not solve anything.

## Masks

A mask is an RGB picture of the same size as the photo:

- red: leave this part out (255 = completely)
- green: prefer this part (255 = strongly)

```bash
aurastitch-cli \
  --input a.png b.png \
  --final-render --final-width 4096 --final-height 2048 \
  --mask 0=mask0.png --mask 1=mask1.png \
  --output pano.png
```

The mask of a retouch patch works the other way round: red says how much of the
patch is used (0 = nothing, 255 = all of it).

## Fisheye and very wide lenses

`align` and `stitch` have a fisheye lens model: use
`--lens-kind fisheye-equidistant`.

Without a subcommand there is also an older, approximate way. It straightens
photos that look like fisheye photos according to their metadata. It is not a
calibrated lens model:

```bash
aurastitch-cli --input a.jpg b.jpg --output out.png --allow-fisheye
```

## Bracketed exposures

Merge exposures of the same view into one picture:

```bash
aurastitch-cli \
  --hdr-merge \
  --input dark.png bright.png \
  --exposure 1.0 4.0 \
  --output merged.png
```

For panoramas from brackets see the [HDR page of the cookbook](cookbook/hdr.md).

## GPU

The desktop app uses the GPU when it can. In the command line tool it is
optional, both when you build it and when you run it:

```bash
cargo run -p aurastitch-cli --release --features gpu -- \
  --input a.png b.png \
  --control-points cps.json \
  --final-render --final-render-profile quality \
  --final-width 4096 --final-height 2048 \
  --gpu prefer \
  --output pano.png
```

- A build without `--features gpu` prints a warning and uses the CPU.
- The GPU can do the warp, the multiband blend, hole filling, tone mapping,
  dithering and the final sRGB encoding. Each stage falls back to the CPU on its
  own when the GPU cannot do it.
- The GPU warp only runs for spherical output from 8-bit photos, without view
  changes in the editor, local warp or seam alignment.
- The CPU result is the reference. The GPU is only there for speed.

## Exports

These commands start from a project file.

```bash
# Panorama and extra files (settings, seams, control points)
aurastitch-cli export --project project.json --out pano.png --bundle pro

# One warped layer per photo; --layered-psd psd also writes a Photoshop document
aurastitch-cli export-layers --project project.json --out-dir layers/

# 360 degree outputs: equirect.png, equirect.jpg with Photo Sphere metadata, and six cube faces
aurastitch-cli export360 --project project.json --out-dir out360/ --mode both

# Also write an old QuickTime VR file, and convert one back
aurastitch-cli export360 --project project.json --out-dir out360/ --mode equirect --qtvr
aurastitch-cli qtvr-convert --input out360/qtvr.mov --out-dir converted/ --mode both

# Check exported files and write a JSON report
aurastitch-cli validate --input out360/equirect.jpg --expect-photosphere --expect-icc --out validation_report.json

# Set position and heading, which later exports embed
aurastitch-cli metadata --project project.json --lat-deg 37.5 --lon-deg -122.25 --heading-deg 90

# Show which settings files are in use
aurastitch-cli config show

# Collect a project and its reports in a zip for a bug report
aurastitch-cli support-bundle --project project.json --out support.zip
```

`export360` needs a project with spherical projection and an output twice as wide
as high. `align` often chooses another projection for a set that is not a full
circle. The size of the output and the projection are project settings.

Outside the `quality` profile, the file extension of the output decides the
format.

## Other programs

### Projects

```bash
# Write an aligned project as a PTGui 12 project
aurastitch-cli export-ptgui --project project.json --out pano.pts

# A small, strict subset of the PanoTools format
aurastitch-cli export-pto --project project.json --out pano.pto
aurastitch-cli import-pto --input pano.pto --out imported.project.json
```

The `.pto` commands keep the size, file names, control points and basic poses.
They do not carry the full lens geometry. Details:
[project files of other programs](interop_pto.md).

### Editors

```bash
# Write a starter configuration, then see what a preset would do
aurastitch-cli external-tools init
aurastitch-cli external-tools handoff --project project.json --preset lightroom_dng --dry-run

# Export with a manifest, edit the file elsewhere, and bring it back as a patch
aurastitch-cli export --project project.json --out out.dng --format dng --handoff-manifest handoff.json
aurastitch-cli handoff-reimport --project project.json --manifest handoff.json

# The same with layers; the second command writes a script for Photoshop
aurastitch-cli export-layers --project project.json --out-dir layers/
aurastitch-cli layers-bridge-photoshop --layers-dir layers/
aurastitch-cli layers-reimport --project project.json --layers-dir layers/
```

- `handoff-reimport` accepts only the file named in the manifest. Name it with
  `--edited` when it is in another folder.
- `layers-reimport` refuses files in the folder that the export did not write.
- Imported files and a report go to `assets/roundtrip/` in the project folder.

Details: [layers and round trips](interop_layers_roundtrip.md).

### Settings files

| File | What is in it |
| --- | --- |
| `external_tools.json` | Editors, and presets for handing files over to them. |
| `hooks.json` | Programs that run before or after a render. Off by default. |
| `adapters.json` | External blenders and control point generators (for example `blend:enblend-v1` and `cpgen:external-json-v1`), with their pinned versions. |

Programs in `adapters.json` come only from your own file. A file in a project
folder (`.aurastitch/adapters.json`) can require a version of a tool that you
have set up, or forbid unverified tools. It cannot add a program.

The desktop app shows the same settings in its Preferences. Defaults for many
computers: [managed configuration](managed_configuration.md).

## Automation

```bash
# Create a project (another name for align)
aurastitch-cli create-project --input a.png b.png --output project.json --template template.json

# Render without a window; an interrupted render continues where it stopped
aurastitch-cli headless --project project.json --out-dir out/ \
  --tile-size 512 --checkpoint-every-tiles 32 --resume

# Turn every folder below jobs_root/ into a job, then run (or continue) the queue
aurastitch-cli batch scan --template template.json --input-dir jobs_root/ \
  --output-dir batch_out/ --pattern "*.jpg" --state batch_out/state.json
aurastitch-cli batch run --state batch_out/state.json --cache-dir batch_out/.aurastitch-cache

# Write and list hooks, then render with them
aurastitch-cli hooks init --project project.json
aurastitch-cli hooks list --project project.json
aurastitch-cli headless --project project.json --out-dir out/ --hooks
```

`aurastitch-cli template new --out template.json --name my-template` writes an
empty template to start from.

`--hooks` runs your own hooks and those in the project folder
(`.aurastitch/hooks.json`). Read that file before you use `--hooks` on a project
that somebody else made.

Records of the hooks that ran are in `<out-dir>/hooks/`. See
[automation hooks](automation_hooks.md),
[templates and batches](cookbook/batch_templates.md) and
[running in a container](headless_container.md).

## Publish to the web

`export-web` writes a folder with a viewer that needs no other files:

```bash
aurastitch-cli export-web --project project.json --out-dir web_bundle/ --mode auto
python3 -m http.server --directory web_bundle/ 8000
```

Then open `http://localhost:8000`.

Your pictures stay yours. The viewer is part of AuraStitch and under its
[licence](../LICENSE): keep the notice at the top of `viewer.js`, and if you
change the viewer, keep its code readable or offer the source.

## Developer tools

`aurastitch-wgpu-preview` is a small separate program that shows an
equirectangular panorama so that you can look around in it:

```bash
cargo run -p aurastitch-wgpu-preview -- preview --image pano.png
```

It also has a `blend` command (two pictures and a mask) and a
`fisheye-to-equirect` command, both for testing GPU code. On an Apple M1 both stop
at the moment with an error about storage textures: the program asks the GPU for
too few of them.

The tests of the GPU code, and the regression sets that compare renders with
stored pictures, are described in [developer setup](dev.md#tests).
