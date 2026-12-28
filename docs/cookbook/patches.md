# Patches (Non-destructive retouch)

This page is about the old panels. The new window is described in [main_window.md](main_window.md). The new window has no retouch tools yet.

App version: 0.1.0

Patches are non-destructive overlays applied after blending.

- Image-source patches copy content from a specific input image.
- Clone-source patches copy content from another panorama location.

## Where in the UI

- Use the `Retouch` tab to add/update/reorder patches.

![Retouch mock](assets/retouch_tab.svg)

## Common workflows

### Hide the tripod (nadir patch)

1. `Retouch` → add a nadir patch.
2. Adjust feather/opacity.
3. `Render output` from Export.

### Replace a seam artifact

1. Add an Image-source patch from the cleanest source image.
2. Keep the region small; increase feather to blend.

## Reversibility

- Disable a patch (toggle) to revert its effect.
- Use Undo/Redo to revert edits quickly.
