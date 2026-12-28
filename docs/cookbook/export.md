# Export Workspace

This page is about the old panels. The new window is described in [main_window.md](main_window.md). There, use Export.

App version: 0.1.0

The Export workspace renders the final panorama using the current project settings.

## Output path

If you leave output path empty, Panobella chooses a default next to the project.

## Metadata fix (Advanced)

Fix metadata injects Photo Sphere metadata and the current project heading/GPS into an existing export without re-stitching.

## Legacy QTVR `.mov` (Advanced)

Some legacy workflows expect a QuickTime `.mov` output.

- Panobella treats QTVR as legacy/compatibility-only; prefer `equirect.jpg` for modern viewers.
- In the desktop Export workspace (Advanced mode), enable the legacy QTVR sidecar toggle to write `<stem>.equirect.jpg` and `<stem>.qtvr.mov` next to the main panorama export.
- QTVR sidecars require a spherical 2:1 equirectangular output.
- CLI export: `panobella-cli export360 --qtvr --project <project.json> --out-dir <dir>` writes `qtvr.mov`.
- CLI conversion: `panobella-cli qtvr-convert --input qtvr.mov --out-dir <dir> --mode equirect|cubemap|both`.
