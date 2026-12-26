# Color Management

AuraStitch uses a small, explicit color pipeline intended to be predictable and deterministic.

## Internal working space

- Internal working space: `linear-srgb` (scene-linear RGB in sRGB primaries)
- All photometric operations (exposure compensation, vignetting correction, seam/blend, patches)
  operate in linear.
- Input decode is explicit:
  - 8/16-bit sources are decoded assuming either `srgb` or `linear` (project/output setting).
  - No platform ICC/color-management APIs are used.

This input-decode policy is also used by HDR bracket merging/exposure-fusion so that merged inputs
remain consistent with the rest of the pipeline.

## Monitor ICC preview compensation

AuraStitch now supports a per-user monitor preview profile layer on top of the project view transform:

- Preferences can keep preview output `unmanaged`, use one global manual ICC profile, or use
  `automatic / per-monitor` mode.
- In `automatic / per-monitor` mode, AuraStitch tracks the current monitor for the editor window
  and can apply a saved ICC override, a config-dir auto-detected profile, or an environment ICC hint
  for that monitor.
- If no usable monitor profile is available, preview falls back safely to unmanaged output and
  reports a warning instead of affecting exports.

Current platform behavior is intentionally conservative:

- macOS / Windows / Linux: current monitor changes are tracked for preview refresh.
- macOS / Windows / Linux: automatic mode first uses saved per-monitor overrides, then checks
  config-dir and environment profile hints (`monitor-icc/<monitor>.icc`,
  `AURASTITCH_MONITOR_ICC_<MONITOR>`, `AURASTITCH_MONITOR_ICC`, `ICC_PROFILE`,
  `DISPLAY_ICC_PROFILE`), otherwise unmanaged fallback.
- Only deterministic matrix/TRC RGB display profiles are applied in-app. Input-only profiles,
  non-RGB profiles, and LUT-heavy monitor profiles are diagnosed and ignored for preview.

Preview compensation is a display-only step. It never changes exported files, so export transforms
remain valid even when a preview monitor profile is missing or unsupported.

## Display/view transforms (OCIO-style)

AuraStitch supports a minimal OCIO-style display/view selection per project:

- Stored in project JSON as `color_management`:
  - `enabled`: whether to apply a view transform
  - `ocio_config`: optional path to an OCIO `.ocio` config (used for validation + UI)
  - `display` / `view`: chosen names

In this build, view transforms are intentionally limited and deterministic:

- `Unmanaged` / `Raw` / `None` => identity (no view transform)
- `ACES 1.0 SDR-video` => an analytic, LUT-free "ACES fitted" approximation

OCIO configs are parsed best-effort to extract display/view *names* for validation and UX.
AuraStitch does not evaluate arbitrary OCIO transform graphs in this milestone.

The view transform is applied at output time (just before output encoding), so preview and
display-referred exports use the same transform chain.

## Output encoding

Output encoding is controlled by `output.colorspace`:

- `srgb` => output values are encoded with the sRGB transfer function
- `linear` => output values are stored linearly (scaled for integer formats)

View transforms (when enabled) run before this encoding step.

## Export color documentation

For display exports written by the Tauri UI (Create -> PNG), AuraStitch writes an adjacent
`*.color.json` sidecar documenting the working space, output encoding, and selected
display/view settings.
