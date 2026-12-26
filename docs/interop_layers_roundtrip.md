# Round-Trip Layered Workflows

AuraStitch's layered export is designed to be round-trip capable.

## Export

Use `aurastitch export-layers` to export a folder containing:

- `manifest.json` (machine-readable, versioned)
- `layer_###.*` warped per-input layers (RGB + alpha)
- `patch_###.*` patch layers (if the project has patches)
- optional `masks/` folder (copied user masks)

The manifest includes stable identifiers (`image_id`, `patch_id`) and deterministic pixel hashes
for each exported layer asset.

## Reimport

Use `aurastitch layers-reimport` to ingest external edits:

- Modified layers are detected by comparing current pixel hashes against the manifest.
- Modified layers are ingested as non-destructive patches using `PatchSource::ExternalLayer`.
- Modified exported masks (if present in the manifest) can be ingested back into the project.
- File names in the manifest are relative to the exported folder. Reimport and the Photoshop bridge
  refuse names, and links, that lead out of it.

Reimport writes new assets under `assets/roundtrip/` and keeps changes reversible (patches can be
disabled or removed; prior project JSON is backed up unless `--no-backup` is used).

## Photoshop bridging

AuraStitch does not currently write PSD/PSB directly.

To assemble an export folder in Photoshop, generate a deterministic JSX bridge script:

```bash
aurastitch layers-bridge-photoshop --layers-dir /path/to/exported_layers
```

Then run the generated `photoshop_import.jsx` inside Photoshop.

Current bridge limitations:

- Best results with `export-layers --format png --layers-mode rgba`.
- Separate alpha files are not currently imported as layer masks by the bridge script.
