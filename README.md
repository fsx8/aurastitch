<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/panobella-wordmark-on-dark.svg">
    <img src="docs/images/panobella-wordmark.svg" alt="Panobella" width="441">
  </picture>
</h1>

Panobella is a panorama stitcher with a desktop app and a command line tool,
written in Rust. You give it overlapping photos. It lines them up, evens out the
exposure and blends them into one picture. Website and downloads:
[panobella.com](https://panobella.com).

![The Panobella window with a panorama of a field with a tree, the four photos below it and the framing controls beside it](docs/images/app.webp)

[![CI](https://github.com/fsx8/panobella/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/fsx8/panobella/actions/workflows/ci.yml)
[![Licence: AGPL-3.0-or-later](https://img.shields.io/badge/licence-AGPL--3.0--or--later-blue)](LICENSE)

![Four overlapping photos of a field with a tree, and below them the panorama made from them](docs/images/stitch.webp)

- Reads JPEG, PNG, TIFF, EXR and DNG.
- Writes JPEG, PNG, TIFF, EXR, DNG, JPEG 2000 and Photoshop files, with 8 or 16 bits
  or as HDR.
- Needs about 5 seconds for the four 12-megapixel photos above, on an Apple M1 with
  default settings. The result has 42 megapixels.
- Has trouble with moving water, crowds and things very close to the camera: they can
  come out cut. Clear sky can show faint steps in brightness.

The photos above were taken without a tripod, so the leaves in front and the field
behind them never line up at the same time. Left: the aligned photos, averaged.
Right: the same place in the panorama, at full size.

| Averaged | Stitched |
| --- | --- |
| ![Leaves in front of a field, doubled and blurred](docs/images/detail-leaves-overlaid.webp) | ![The same leaves, sharp](docs/images/detail-leaves-stitched.webp) |

The stitched pictures were made with the optional `gradient` blend; the window shows
the default one.

## Status

Current release: [v0.1.0](https://github.com/fsx8/panobella/releases/tag/v0.1.0).
Settings and project files can still change.

| System | State |
| --- | --- |
| macOS on Apple silicon | Developed and used here. Available via Homebrew or `.zip`. |
| Linux (x64 and ARM) | `.AppImage`, `.deb`, `.rpm` and CLI `.tar.gz` packages, tested automatically. |
| Windows | Compiles from source, but nobody tests it regularly. Expect problems. |

Known problems and plans are in the [roadmap](ROADMAP.md).

## Install

### macOS (Apple silicon)

On a Mac with Apple silicon and macOS 13 or newer you can use
[Homebrew](https://brew.sh). Panobella is not notarized: Apple has not checked it.
The Homebrew package removes the download mark from the app, so macOS does not check
it either and opens it without a warning. You have to trust this project instead.

```bash
brew install --cask fsx8/tap/panobella   # the desktop app
brew install fsx8/tap/panobella-cli      # the command line tool
```

`brew upgrade` installs new versions. Direct `.zip` and `.tar.gz` downloads with
checksums are on the [releases page](https://github.com/fsx8/panobella/releases/latest).

### Linux (x64 and ARM)

Download the `.AppImage`, `.deb`, `.rpm` or CLI `.tar.gz` (with `SHA256SUMS`) from
the [releases page](https://github.com/fsx8/panobella/releases/latest), or install
the command line tool with Homebrew:

```bash
brew install fsx8/tap/panobella-cli
```

### Build from source

You need [Rust](https://rustup.rs) and a C compiler; the app also needs
[Node](https://nodejs.org) 26 and [pnpm](https://pnpm.io) 12. On a Mac,
`xcode-select --install` provides the compiler. For Linux packages see
[developer setup](docs/dev.md#linux).

```bash
git clone https://github.com/fsx8/panobella.git
cd panobella
```

For the command line tool:

```bash
cargo build -p panobella-cli --release
```

The program is then `target/release/panobella-cli`.

For the desktop app (isolated from any installed release):

```bash
cd crates/panobella-tauri
pnpm install
pnpm run tauri:dev
```

To build an app that you can put in your Applications folder, follow
[build and install the app](docs/release/LOCAL_PUBLISH.md).

## Quick start

In the app, drop the photos of one panorama on the window. They are lined up and
joined right away. Check projection, horizon and crop, then export. The
[main window page](docs/cookbook/main_window.md) says more.

For the command line, the repository contains six small photos to try:

```bash
./target/release/panobella-cli stitch -i crates/panobella-tests/datasets/real-boat/*.jpg --out boat.png
```

This writes a panorama of a river with drifting ice, and a project file next to it
(`boat.panobella.json`). The edges are uneven because the photos end there; crop them
in the app or in a photo editor. With your own photos:

```bash
./target/release/panobella-cli stitch -i ~/Pictures/valley/*.jpg --out valley.jpg
```

It works best when neighbouring photos overlap by about a third, exposure and focus
stay fixed, and you turn the camera around its lens instead of walking.

The [command line guide](docs/cli.md) covers masks, HDR brackets, fisheye lenses,
360 degree output, layers and batches.

## How it works

```mermaid
flowchart LR
  A[Your photos] --> B[Align<br/>match and solve]
  B --> C[(Project file)]
  C --> D[Even out<br/>the light]
  D --> E[Choose<br/>the seams]
  E --> F[Warp<br/>and blend]
  F --> G[Panorama]
```

The solved positions stay in the project file, so you can change a setting and
render again without a new alignment. The picture is computed on the CPU; a GPU
can speed up some steps. More in [architecture](docs/architecture.md).

The tests compare new renders with stored panoramas, so an unintended change of the
picture shows up.

## More

- [All documentation](docs/README.md)
- [Command line guide](docs/cli.md)
- [Cookbook for the desktop app](docs/cookbook/README.md)
- [Questions, bugs and bad stitches](https://github.com/fsx8/panobella/issues/new/choose)
- [Reporting a security problem](SECURITY.md)

## Contribute

Bug reports, photo sets that go wrong, translations and code are all useful.
[CONTRIBUTING.md](CONTRIBUTING.md) explains the setup, the tests and what a pull
request needs.

## Licence

Panobella is free software under the
[GNU Affero General Public License, version 3 or later](LICENSE). If you change it
and let others use it over a network, you have to offer them your source code.
Third-party data and its terms are listed in the
[third-party notices](docs/reference/third_party_notices.md).

Panobella is an independent project, not connected to the makers of PTGui,
Hugin or Lightroom; their names appear only to describe file formats and
comparisons.
