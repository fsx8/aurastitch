# Masks

This page is about the old panels. The new window is described in [main_window.md](main_window.md). There, masks are painted in Masks.

App version: 0.1.0

Masks are RGB masks applied per source image:

- Red channel: exclude (255 fully excluded)
- Green channel: include preference (255 strongly preferred)

Masks influence seam finding/blending and related stages.

## Where in the UI

- Use the `Masking` tab to paint/clear/invert masks.

![Mask overlay mock](assets/mask_overlay.svg)

## Common workflows

### Exclude a moving object

1. In `Masking`, pick the image you want to exclude from.
2. Paint Red over the moving subject.
3. Re-run `Align images` (preview) if needed.
4. `Render output` from Export.

### Prefer one exposure in a region

1. Paint Green over the region in the preferred image.
2. Keep other images unmodified.
3. Re-run `Render output` from Export.

## Notes

- Mask files live under the project `assets/` folder.
- Mask dimensions must match the underlying image.
