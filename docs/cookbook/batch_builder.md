# Batch Builder Workspace

App version: 0.1.0

Batch Builder Workspace scans an input folder, explains grouping results, and lets you turn the reviewed outcome into projects plus a resumable batch queue.

## Grouping Preview

- Configure a grouping mode (EXIF-time or multi-camera modes).
- Preview proposed panorama groups, warnings, and unassigned images.
- Choose how naive timestamps should be interpreted when capture metadata does not include a timezone offset.
- Apply structured manual overrides (assign/unassign images by slot) and export a manifest.

## Manifests

- Export a grouping manifest to make results reproducible and support-bundle friendly.
- Importing a manifest is strict: unknown fields, missing inputs, duplicate membership, or invalid bracket references fail clearly.
- Imported manifests still surface explanation events so reviewers can understand the imported grouping state.

## Build Output

- Choose a template and an output directory.
- Write per-job `project.json` files and a resumable batch queue (`batch_state.json`).
- Review warnings and unassigned items before building output so the manifest matches what you expect.
