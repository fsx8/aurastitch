# Changelog

Changes notable to photographers and users of the command line tool.

## 0.1.0 (unreleased)

First public version of Panobella, a panorama stitcher with a desktop app and a
command line tool (`panobella-cli`). Project files and settings can still
change.

### What it does

- **Automatic stitching:** drop overlapping photos in, align them, even out
  exposure and white balance, choose seams, and blend them into one panorama.
- **Input formats:** JPEG, PNG, TIFF, EXR and DNG.
- **Output formats:** JPEG, PNG, TIFF, EXR, DNG, JPEG 2000 and Photoshop
  files (8-bit, 16-bit, or HDR). Layered PSD/PSB export and per-image layers
  are available from the command line.
- **Projections and framing:** rectilinear, cylindrical, equirectangular
  (360 degree), stereographic, Mercator and fisheye projections, with
  automatic leveling, crop and horizon controls.
- **Editing tools:** control points, exclude and prefer masks, seam pins,
  non-destructive patches, exposure fusion, and an optional `gradient` blend
  for smoother sky transitions.
- **Saved solutions:** aligned camera positions stay in the project file, so
  changing export or blend settings renders again without re-aligning.
- **Command line:** `panobella-cli` supports one-shot `stitch`, separate
  `align` and `export`, `--version`, batch runs, HDR brackets, 360 degree
  outputs, web viewers and basic PTGui/PTO project interchange.
- **Languages:** English, Spanish and French in the desktop app.
- **Privacy:** photos stay on your computer. The app has no account, no
  tracking and does not contact a server.

### Known problems

- **Sky steps:** clear sky can show faint brightness steps with the default
  `multiband` blend. The optional `gradient` blend avoids them on many sets
  but only supports 8-bit in-memory renders.
- **Moving subjects and close foregrounds:** moving water, crowds and objects
  very close to the camera can come out cut or ghosted.
- **Camera RAW:** only DNG is supported directly. Convert CR3, NEF, ARW, RAF
  and other camera raw files to DNG first.
- **No Apple notarization:** the macOS app for Apple silicon is not notarized.
  Homebrew removes the download mark on install; manual `.zip` installs need
  **System Settings > Privacy & Security > Open Anyway**.
- **Linux and Windows:** Linux builds and tests automatically in CI, but
  desktop packages have not been tested by users yet. Windows compiles, but
  nobody tests it regularly — expect problems.
- **GPU preview tools:** `panobella-wgpu-preview blend` and
  `fisheye-to-equirect` fail on Apple M1 adapters because the requested
  storage texture limit is too low.
