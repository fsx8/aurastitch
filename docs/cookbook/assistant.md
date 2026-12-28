# Setup Workspace

This page is about the old panels. The new window is described in [main_window.md](main_window.md).

App version: 0.1.0

The Setup workspace is the fastest guided entry into a typical stitch:

- import images
- align (preview)
- optionally apply a recipe
- render the final output

## Automatic leveling and seams

New desktop projects enable image-based leveling during Align. When capture
orientation metadata cannot establish gravity, Align looks for a consistent
sea horizon or upright structures across the overlapping images. Project
Settings controls image-based leveling and the master auto-level switch.

New desktop projects also use graph-cut seams. In overlaps with foreground
parallax, the seam gives each region a primary source to reduce doubled
edges. You can change the seam settings in Exposure or guide the choice
with a mask in the Panorama Editor.

## Dual Fisheye (One-shot 360)

Enable Dual Fisheye when your camera produces a single image containing two fisheye circles (front/back). Choose the closest model preset, then run Align.

## Offline tutorial

The offline tutorial creates a tiny sample project on disk so you can practice: import -> align -> export.

## Control Point Assistant

If Align fails to find enough control points between some image pairs, the Control Point Assistant lists candidate pairs and hints.

- Analyze scans potential overlapping pairs and reports missing/inconsistent matches.
- Jump opens the Editor focused on the problematic source.
- Regenerate CPs retries control point generation for the selected pair(s).
