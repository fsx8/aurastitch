# HDR workflows

App version: 0.1.0

HDR workflows include:

- merge brackets to HDR
- exposure fusion
- tonemapping for display

## Project settings

Key settings live in `Photometric`:

- `hdr_workflow`: none | merge_to_hdr | exposure_fusion
- `tonemap`: exposure/contrast/saturation/gamma (bounded; used as a view transform)

View transforms live in `ColorManagement`:

- `enabled` + (`display`, `view`, optional `ocio_config`)

## View transform semantics

- Tone mapping is treated as a view transform.
- Preview and SDR exports apply tone mapping (when `hdr_workflow=merge_to_hdr`).
- HDR exports (`exr`, `tiff32f`) remain scene-linear float and do not bake tone mapping or OCIO view transforms.

## Tone map parameter ranges

- `exposure`: EV/stops, clamped to [-10, 10]
- `contrast`: S-curve exponent, clamped to [0.1, 4]
- `saturation`: luma mix factor, clamped to [0, 4]
- `gamma`: display gamma control (2.2 = identity), clamped to [0.5, 4]

## Tone-map operator selection

The compression-curve operator is selectable (CLI `--tonemap-operator` / `--tm-white-point` without a subcommand, project
`tonemap.operator` + `tonemap.white_point`, desktop Colour and tone or, in the old panels, Exposure):

- `classic` (default — the historical pipeline, byte-identical to builds
  predating the field),
- `extended_reinhard` (per-channel with an adjustable white-point shoulder;
  the scene-linear `white_point` maps to display 1.0),
- `filmic_hable` (Hable/Uncharted 2 rational spline, published constants,
  linear white 11.2 normalized to 1.0).

The operator round-trips through project JSON; a typo in
`--tonemap-operator` is a hard CLI error, not a silent fallback to classic.

## Example (conceptual)

```json
{
  "photometric": {
    "hdr_workflow": "merge_to_hdr",
    "tonemap": { "exposure": 0.0, "contrast": 1.0, "saturation": 1.0, "gamma": 2.2 }
  }
}
```

## HDR export metadata

- `exr`: embeds standard `chromaticities` (Rec.709 / D65) and a software/comment hint.
- `tiff16f`: uses IEEE half-float samples (`SampleFormat=IEEEFP`, `BitsPerSample=16`).
- `tiff32f`: uses IEEE float samples (`SampleFormat=IEEEFP`, `BitsPerSample=32`).
- `dng`: uses the same scene-linear float data model as TIFF with deterministic DNG identification and linear-color tags.

## Half-float headroom

- Half-float exports are written scene-linear with no automatic gain scaling.
- Finite highlight headroom is limited to the IEEE-754 half-float maximum magnitude (`65504`).
- Values outside that finite range are clamped deterministically; `NaN` is sanitized to `0`.

## Compression defaults

- TIFF/DNG default to lossless `zip`/Deflate compression.
- EXR defaults to `zip`; `piz`, `dwaa`, `htj2k256`, `rle`, and `none` are selectable with `--exr-compression`.

## Notes

- HDR can change output determinism if input decoding differs; keep `output.input_assume` consistent.
- Bracket merging and exposure fusion honor `output.input_assume` for 8/16-bit sources.
