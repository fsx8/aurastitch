# Output Color Profiles

App version: 0.1.0

AuraStitch supports a small, documented set of output color profiles for deterministic exports.

## Supported profiles

- `auto`
- `srgb` (BT.709 primaries + sRGB transfer)
- `linear` (BT.709 primaries + linear transfer)
- `display_p3` (Display P3 primaries + sRGB transfer)
- `linear_display_p3` (Display P3 primaries + linear transfer)
- `rec2020` (Rec.2020 primaries + sRGB transfer)
- `linear_rec2020` (Rec.2020 primaries + linear transfer)
- `aces_cg` (ACEScg — AP1 primaries, scene-linear; HDR-appropriate, mirrors
  `linear_rec2020` in the auto policy)
- `aces2065_1` (ACES2065-1 — AP0 primaries, scene-linear; HDR-appropriate)

## Per-export kind settings (LDR vs HDR)

Project settings live in `output`:

```json
{
  "output": {
    "format": "png",
    "ldr_profile": "display_p3",
    "hdr_profile": "linear_rec2020",
    "colorspace": "srgb",
    "input_assume": "srgb"
  }
}
```

Notes:

- `output.ldr_profile` applies to SDR / 8-16 bit outputs.
- `output.hdr_profile` applies to float HDR outputs (`exr`, `tiff16f`, `tiff32f`, `dng`). HDR profiles must be linear (the ACES presets count: they are scene-linear by definition).
- If `ldr_profile` is not set, AuraStitch falls back to the legacy `output.colorspace` field.
- If `hdr_profile` is not set, AuraStitch defaults to `linear` for backwards compatibility.

## Auto policy

`auto` is deterministic and format-aware:

- LDR + `jpeg` => `srgb`
- LDR + `png`/`tiff16` => `display_p3`
- HDR (float) => `linear_rec2020`

If an unsupported profile is requested, or a non-linear profile is requested for HDR, AuraStitch falls back to `auto` and records the decision in the `.color.json` sidecar.

## Compatibility matrix

AuraStitch embeds color metadata where the format supports it, otherwise it writes a sidecar.

| Format | Kind | Pixel encoding | Embedded metadata | Sidecar |
| --- | --- | --- | --- | --- |
| `png` | LDR | RGBA8 | ICC via `iCCP` chunk | `.color.json` |
| `jpeg` | LDR | RGB8 | ICC via APP2 `ICC_PROFILE` segments; optional XMP via APP1 | `.color.json` |
| `tiff16` | LDR | RGB16 | ICC via TIFF tag 34675 (`ICCProfile`) | `.color.json` |
| `tiff16f` | HDR | RGB f16 | ICC via TIFF tag 34675 (`ICCProfile`) | `.color.json` |
| `tiff32f` | HDR | RGB f32 | ICC via TIFF tag 34675 (`ICCProfile`) | `.color.json` |
| `dng` | HDR | RGB f16/f32 | DNG tags + optional ICC via tag 34675 | `.color.json` |
| `exr` | HDR | RGB f32 | Chromaticities attribute | `.icc` (profile bytes) + `.color.json` |

## Read-back validation

For AuraStitch-produced outputs, unit tests validate profile embedding by reading back:

- PNG `iCCP`
- JPEG APP2 `ICC_PROFILE`
- TIFF/DNG ICC tag 34675
- EXR chromaticities + `.icc` sidecar
