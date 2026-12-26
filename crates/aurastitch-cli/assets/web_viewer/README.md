# AuraStitch Viewer Platform

This folder is embedded into the `aurastitch-cli export-web` / `export-tour` outputs.

## Files

- `index.html`: standalone viewer.
- `embed.html`: minimal embed example (creates a viewer instance via the JS API).
- `viewer.js`: viewer runtime (tour loading, hotspots, deep-zoom streaming).
- `style.css`: default UI styles.
- `theme.css`: optional user overrides.

## Config loading

The viewer tries (in order):

1) `./tour.json` (multi-scene tour)
2) `./config.json` (single scene)

## JS Embed API (versioned)

The module exports `AuraStitchViewer`.

- `AuraStitchViewer.API_VERSION`: API major version.
- `AuraStitchViewer.create({ container, tourPath, configPath, tourConfig, tourConfigUrl, sceneConfig, sceneConfigUrl }) -> Promise<Viewer>`

`Viewer` methods:

- `loadScene(sceneId)`
- `setViewDeg({ yaw_deg, pitch_deg, fov_deg })`
- `getViewDeg() -> { yaw_deg, pitch_deg, fov_deg }`
- `toggleFullscreen()` / `enterFullscreen()` / `exitFullscreen()`
- `destroy()`

Direct-config notes:

- `tourConfig` / `sceneConfig` let desktop shells or embeds provide already-loaded JSON instead of fetching `tour.json` / `config.json` from the current page.
- `tourConfigUrl` / `sceneConfigUrl` define the base URL used to resolve relative asset paths (for example local-disk bundle assets in the standalone viewer app).

Backward compatibility:

- `config.json` version 1 is still supported.

CI smoke checks:

- `viewer.js` is importable as an ES module in Node (no DOM required at import time), and the exported `AuraStitchViewer.API_VERSION` is asserted in `crates/aurastitch-cli/tests/viewer_js_node_import_smoke.rs`.

## Theming

Two supported approaches:

1) Edit `theme.css` and override CSS variables (e.g. `--as-accent`).
2) Provide `theme.vars` in `tour.json` / `config.json`; the viewer applies them at runtime.

Notes:

- `theme.css_path` (if present) is treated as an optional CSS file containing variable assignments; the viewer may fetch it and apply variables at runtime.
- Theme variables are applied to the viewer root element, so multiple viewer instances can coexist on one page without clobbering each other.

## Deep-zoom streaming and mobile fallback

When a scene provides `deep_zoom_manifest`, the viewer streams tiles progressively.

Mobile strategy (predictable defaults):

- Cap max concurrent tile requests.
- Cap tile cache entry count.
- Cap maximum streamed resolution level based on device heuristics.

## Standalone local viewer inputs

The standalone desktop viewer app built on this runtime accepts:

- local equirect panorama files (`.jpg`, `.jpeg`, `.tif`, `.tiff`, `.png`),
- AuraStitch viewer bundle folders (`tour.json` or `config.json`),
- direct `tour.json` / `config.json` manifests,
- direct deep-zoom `manifest.json` files.

Known limitations:

- Embedded orientation metadata is auto-read only from JPEG/TIFF XMP.
- For the largest panoramas, prefer a bundle or deep-zoom manifest so the runtime can stream tiles from disk instead of loading one huge raster.
