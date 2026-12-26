/**
 * PE live photometric preview stages: frontend-only
 * white-balance + tone-mapping delta stages applied over the decoded
 * `editor_render_preview` frame. No engine round-trip per sidebar edit; the
 * next engine preview render reconciles exactly (the decoded frame plus the
 * settings snapshot it was rendered with are the base of every delta).
 *
 * Ported engine math (formula-level ports, constants verified against the
 * Rust implementation with a scratch harness — do not "simplify" them):
 *  - White-balance gains: `crates/aurastitch-core/src/photometric/white_balance.rs:73`
 *    (`kelvin_to_rgb_gains`, approximation based on standard color science
 *    principles; the normalization to the brightest channel and the `^2.2`
 *    gain shaping are deliberate engine behavior).
 *  - Tone-map stack: `crates/aurastitch-core/src/hdr.rs:1090`
 *    (`apply_tonemap_to_pixel_with_mode`): sanitize (`hdr.rs:641`) → exposure
 *    `x * 2^exposure` (`hdr.rs:1050`) → operator curve (`hdr.rs:1079`) →
 *    contrast S-curve (`hdr.rs:1109`) → saturation around Rec.709 luma
 *    (`hdr.rs:1125`) → gamma `clamp(v)^(1/(gamma/2.2))` skipped at 2.2
 *    (`hdr.rs:1131`).
 *  - Operator curves (`hdr.rs:1079-1088`): classic `v/(1+v)`;
 *    extended Reinhard `v*(1+v/white^2)/(1+v)` (input `white` maps to 1.0);
 *    Hable filmic `hable(v)/hable(11.2)` with the published constants
 *    (`hdr.rs:1063`).
 *  - sRGB transfer: `hdr.rs:745` (`srgb_to_linear`) / `hdr.rs:753`
 *    (`linear_to_srgb`); the u8 encode clamps to [0,1] first
 *    (`crates/aurastitch-core/src/color/transfer.rs:19`).
 *  - Engine policy mirrored by `effectiveTonemap`: `tonemap_from_project`
 *    (tonemap only under `hdr_workflow === "merge_to_hdr"`,
 *    `crates/aurastitch-pipeline/src/lib.rs:6478`) and
 *    `tonemap_mode_from_project` (ExposureOnly when the editor preview mode is
 *    true-HDR, `lib.rs:6494`): under ExposureOnly the engine stops after the
 *    exposure stage (`hdr.rs:1097`), so the operator/contrast/saturation/
 *    gamma stages are preview-inert exactly as in the render.
 *
 * Pipeline order of operations (documented contract, matched to the engine):
 *  1. The engine bakes, per preview render: WB gains multiplicatively in
 *     linear light pre-blend (`aurastitch-pipeline/src/lib.rs:2973`), then —
 *     post-blend — the tone-map stack above, then the sRGB encode. Previews
 *     are undithered (`lib.rs:4100`).
 *  2. The frontend delta over a decoded frame therefore runs in engine order:
 *     sRGB-decode → un-tonemap (inverse of the baked stack, exposure stage
 *     included) → multiply the white-balance delta gains (scene-linear
 *     point) → re-apply the current tone-map stack (its exposure stage
 *     included) → multiply the PE display exposure → sRGB-encode.
 *  3. The PE display-exposure control applies LAST, in linear light before
 *     the encode — the same slot the live renderer's `u_exposure_scale` uses
 *     (`crates/aurastitch-tauri/src/workbench/renderer/gl/shaders.ts:434/477`);
 *     it is view-local and never baked into engine frames. It rides along
 *     only while a photometric delta overlay is visible (the raw settle frame
 *     keeps ignoring it, as before). It is distinct from the tonemap
 *     `exposure` param, which applies FIRST inside the stack (`hdr.rs:1096`).
 *
 * Exactness: the WB delta is an exact linear gain ratio. The tonemap delta
 * inverts the baked stack analytically (closed-form inverses for classic and
 * extended Reinhard, deterministic bisection for Hable; contrast/saturation/
 * gamma invert exactly on their domains) — exact up to the engine's own
 * clamps (values crushed to 0/1 by the contrast/gamma clamps cannot be
 * recovered; the operator clamp edges invert to their boundary values) and
 * 8-bit frame quantization. When the baked saturation is 0 the un-tonemap is
 * mathematically impossible; the stage degrades to the documented
 * forward-only approximation (`StageSpec.degraded`) — the current stack is
 * applied over the frame as-is.
 *
 * Exposure fusion stays deliberately inert: live fusion is a
 * multi-image operation the single decoded frame cannot express.
 */

/** serde defaults of the global white balance (`WhiteBalanceParams::default_kelvin/tint`,
 * photometric/white_balance.rs:32-38): the "no deliberate override" state. */
export const ENGINE_WB_NEUTRAL: Readonly<WbState> = { kelvin: 5500, tint: 0 };

/** serde defaults of core `ToneMapParams` (hdr.rs:698-712). Distinct from the
 * B1 sections' gray-display fallback — this is what the engine renders when a
 * project carries no explicit tonemap object. */
export const ENGINE_TONEMAP_DEFAULTS: Readonly<Required<TonemapSettings>> = {
  exposure: 0,
  contrast: 1,
  saturation: 1,
  gamma: 2.2,
  operator: "classic",
  white_point: 4,
};

export type WbState = { kelvin: number; tint: number };

export type TonemapOperatorId = "classic" | "extended_reinhard" | "filmic_hable";

export type TonemapSettings = {
  exposure: number;
  contrast: number;
  saturation: number;
  gamma: number;
  operator?: TonemapOperatorId;
  white_point?: number;
};

/** The effective tone-map stage the engine applies to a preview render:
 * `null` = no tonemap stage (workflow not merge_to_hdr). */
export type EffectiveTonemap =
  | { mode: "exposure_only"; exposure: number }
  | {
      mode: "full";
      exposure: number;
      contrast: number;
      saturation: number;
      gamma: number;
      operator: TonemapOperatorId;
      white_point: number;
    };

/** White-balance + tonemap state of one preview frame (or of the pending
 * project settings). */
export type StageState = { wb: WbState; tm: EffectiveTonemap | null };

/** The settings a decoded frame was rendered with — the delta base. */
export type StageBase = StageState;

/** One computed delta to apply over a decoded frame. `null` = identity (no
 * overlay). Built by `computeStageSpec`, consumed by `applyPhotometricStages`. */
export type StageSpec = {
  /** Linear-light gain ratio current/base per channel. */
  wbDelta: [number, number, number];
  /** The baked (base) and pending (current) effective tonemap stages. */
  base: EffectiveTonemap | null;
  current: EffectiveTonemap | null;
  /** True when the baked stack could not be inverted (base saturation 0):
   * the application degrades to the forward-only approximation. */
  degraded: boolean;
  /** PE display exposure (2^displayEv), applied last in linear light. */
  displayExposureScale: number;
};

// ---------------------------------------------------------------------------
// Ported scalar math (engine-cited; verified against the Rust constants).
// ---------------------------------------------------------------------------

/** Port of `kelvin_to_rgb_gains` (photometric/white_balance.rs:73-129). */
export function kelvinToRgbGains(kelvin: number, tint: number): [number, number, number] {
  if (kelvin === 0) {
    const redBlue = 1 - tint / 2;
    const green = 1 + tint;
    const peak = Math.max(redBlue, green);
    return [redBlue / peak, green / peak, redBlue / peak];
  }
  const k = kelvin / 100;
  let r: number;
  let g: number;
  let b: number;

  // Red
  if (k <= 66) {
    r = 255;
  } else {
    r = k - 60;
    r = 329.69873 * Math.pow(r, -0.13320476);
    r = clampF32(r, 0, 255);
  }

  // Green
  if (k <= 66) {
    g = k;
    g = 99.4708 * Math.log(g) - 161.11957;
    g = clampF32(g, 0, 255);
  } else {
    g = k - 60;
    g = 288.12216 * Math.pow(g, -0.075514846);
    g = clampF32(g, 0, 255);
  }

  // Blue
  if (k >= 66) {
    b = 255;
  } else {
    b = k - 10;
    b = 138.51773 * Math.log(b) - 305.0448;
    b = clampF32(b, 0, 255);
  }

  // Normalize to 1.0 and apply tint.
  const maxVal = rustMax(r, rustMax(g, b));
  let rGain = Math.pow(r / maxVal, 2.2);
  let gGain = Math.pow(g / maxVal, 2.2);
  let bGain = Math.pow(b / maxVal, 2.2);

  // Positive tint -> more green, negative tint -> more magenta.
  gGain *= 1.0 + tint;
  rGain *= 1.0 - tint / 2.0;
  bGain *= 1.0 - tint / 2.0;

  // Normalize gains so the brightest channel is 1.0.
  const maxGain = rustMax(rGain, rustMax(gGain, bGain));
  if (maxGain > 0) {
    rGain /= maxGain;
    gGain /= maxGain;
    bGain /= maxGain;
  }

  return [rGain, gGain, bGain];
}

/** Rust `f32::clamp` semantics: NaN input passes through (all comparisons
 * false). Used so the ported gain math reproduces engine NaN behavior. */
function clampF32(v: number, min: number, max: number): number {
  if (v < min) return min;
  if (v > max) return max;
  return v;
}

/** Rust `f32::max` semantics: NaN-ignoring (JS `Math.max` propagates NaN). */
function rustMax(a: number, b: number): number {
  if (Number.isNaN(a)) return b;
  if (Number.isNaN(b)) return a;
  return a > b ? a : b;
}

/** Port of `hdr.rs:745 srgb_to_linear`. */
export function srgbToLinear(v: number): number {
  if (v <= 0.04045) {
    return v / 12.92;
  }
  return Math.pow((v + 0.055) / 1.055, 2.4);
}

/** Port of `hdr.rs:753 linear_to_srgb`. */
export function linearToSrgb(v: number): number {
  if (v <= 0.0031308) {
    return v * 12.92;
  }
  return 1.055 * Math.pow(v, 1.0 / 2.4) - 0.055;
}

/** Port of `hdr.rs:1063 hable_curve` (published Uncharted 2 constants). */
export function hableCurve(v: number): number {
  const A = 0.15;
  const B = 0.5;
  const C = 0.1;
  const D = 0.2;
  const E = 0.02;
  const F = 0.3;
  return (v * (A * v + C * B) + D * E) / (v * (A * v + B) + D * F) - E / F;
}

/** Port of `hdr.rs:1079 tonemap_operator_curve` (inputs below zero clamp to
 * zero; output NOT clamped — downstream stages clamp, hdr.rs:1073-1078). */
export function tonemapOperatorCurve(
  v: number,
  operator: TonemapOperatorId,
  whitePoint: number,
): number {
  const x = Math.max(0, v);
  switch (operator) {
    case "classic":
      return x / (1 + x);
    case "extended_reinhard":
      return (x * (1 + x / (whitePoint * whitePoint))) / (1 + x);
    case "filmic_hable":
      return hableCurve(x) / hableCurve(11.2);
  }
}

/** Port of `ToneMapParams::sanitized` (hdr.rs:641-682): clamp every control
 * into the documented engine range, replace non-finite with the serde
 * default. Applied at ingestion (once per stage computation), like the
 * engine's per-call sanitize. */
export function sanitizeTonemap(
  params: TonemapSettings | null | undefined,
): EffectiveTonemap & { mode: "full" } {
  const p = params ?? ENGINE_TONEMAP_DEFAULTS;
  const operator: TonemapOperatorId =
    p.operator === "extended_reinhard" || p.operator === "filmic_hable" ? p.operator : "classic";
  return {
    mode: "full",
    exposure: sane(p.exposure, ENGINE_TONEMAP_DEFAULTS.exposure, -10, 10),
    contrast: sane(p.contrast, ENGINE_TONEMAP_DEFAULTS.contrast, 0.1, 4),
    saturation: sane(p.saturation, ENGINE_TONEMAP_DEFAULTS.saturation, 0, 4),
    gamma: sane(p.gamma, ENGINE_TONEMAP_DEFAULTS.gamma, 0.5, 4),
    operator,
    white_point: sane(
      p.white_point ?? ENGINE_TONEMAP_DEFAULTS.white_point,
      ENGINE_TONEMAP_DEFAULTS.white_point,
      0.1,
      100,
    ),
  };
}

function sane(v: number, fallback: number, min: number, max: number): number {
  if (!Number.isFinite(v)) return fallback;
  return clampF32(v, min, max);
}

/**
 * Mirror of the engine's preview tonemap policy: `tonemap_from_project`
 * (aurastitch-pipeline/src/lib.rs:6478 — tonemap only under merge_to_hdr) +
 * `tonemap_mode_from_project` (lib.rs:6494 — ExposureOnly when the editor
 * preview mode is true_hdr). `hdrWorkflow`/`previewMode` carry the raw
 * project strings; unknown values read as the serde defaults ("none" /
 * display-referred), matching the Rust enum fallbacks.
 */
export function effectiveTonemap(
  hdrWorkflow: string | undefined,
  tonemap: TonemapSettings | null | undefined,
  previewMode: string | undefined,
): EffectiveTonemap | null {
  if ((hdrWorkflow ?? "none") !== "merge_to_hdr") return null;
  const s = sanitizeTonemap(tonemap);
  if ((previewMode ?? "display_referred") === "true_hdr") {
    // hdr.rs:1097 — ExposureOnly stops after the exposure stage.
    return { mode: "exposure_only", exposure: s.exposure };
  }
  return s;
}

/** Panorama-level WB state of a project, including serde defaults for absent fields. */
export function effectiveWb(photometric: { wb_kelvin?: number; wb_tint?: number }): WbState {
  return {
    kelvin: photometric.wb_kelvin ?? ENGINE_WB_NEUTRAL.kelvin,
    tint: photometric.wb_tint ?? ENGINE_WB_NEUTRAL.tint,
  };
}

/** Stage state (WB + effective tonemap) of a project's photometric settings
 * under the given editor preview mode. */
export function stageStateFromProject(
  photometric: {
    wb_kelvin?: number;
    wb_tint?: number;
    hdr_workflow?: string;
    tonemap?: TonemapSettings | null;
  },
  previewMode: string | undefined,
): StageState {
  return {
    wb: effectiveWb(photometric),
    tm: effectiveTonemap(photometric.hdr_workflow, photometric.tonemap, previewMode),
  };
}

/** Whether to fetch a layer for live overlay processing. Legacy 5500/0
 * projects already carry their white balance in the base preview. */
export function stageStateIsActive(state: StageState): boolean {
  const wbNeutral =
    (state.wb.kelvin === ENGINE_WB_NEUTRAL.kelvin && state.wb.tint === 0) ||
    (state.wb.kelvin === 0 && state.wb.tint === 0);
  return !wbNeutral || state.tm !== null;
}

function tmEquals(a: EffectiveTonemap | null, b: EffectiveTonemap | null): boolean {
  if (a === null || b === null) return a === b;
  if (a.mode !== b.mode) return false;
  if (a.mode === "exposure_only" && b.mode === "exposure_only") return a.exposure === b.exposure;
  if (a.mode === "full" && b.mode === "full") {
    return (
      a.exposure === b.exposure &&
      a.contrast === b.contrast &&
      a.saturation === b.saturation &&
      a.gamma === b.gamma &&
      a.operator === b.operator &&
      a.white_point === b.white_point
    );
  }
  return false;
}

/**
 * Compute the pending delta between the current project stages and the base
 * a decoded frame was rendered with. Returns `null` when the delta is
 * identity (nothing to preview — the raw frame is already correct).
 */
export function computeStageSpec(
  current: StageState,
  base: StageBase,
  displayExposureScale: number,
): StageSpec | null {
  const wbChanged = current.wb.kelvin !== base.wb.kelvin || current.wb.tint !== base.wb.tint;
  const tmChanged = !tmEquals(current.tm, base.tm);
  if (!wbChanged && !tmChanged) return null;

  // WB delta: exact linear gain ratio; skipped (identity) when either side is
  // non-finite or the denominator is zero.
  let wbDelta: [number, number, number] = [1, 1, 1];
  if (wbChanged) {
    const gc = kelvinToRgbGains(current.wb.kelvin, current.wb.tint);
    const gb = kelvinToRgbGains(base.wb.kelvin, base.wb.tint);
    if (
      gc.every((v) => Number.isFinite(v) && v >= 0) &&
      gb.every((v) => Number.isFinite(v) && v >= 0)
    ) {
      wbDelta = [
        gb[0] > 0 ? gc[0] / gb[0] : 1,
        gb[1] > 0 ? gc[1] / gb[1] : 1,
        gb[2] > 0 ? gc[2] / gb[2] : 1,
      ];
      if (!wbDelta.every(Number.isFinite)) wbDelta = [1, 1, 1];
    }
  }

  // Degradation: a baked saturation of 0 destroys chroma information — the
  // un-tonemap is impossible, so the stage falls back to the documented
  // forward-only approximation.
  const degraded = base.tm !== null && base.tm.mode === "full" && base.tm.saturation <= 0;

  return {
    wbDelta,
    base: base.tm,
    current: current.tm,
    degraded,
    displayExposureScale,
  };
}

// ---------------------------------------------------------------------------
// Single-pass stage application over a decoded RGBA8 preview bitmap.
// ---------------------------------------------------------------------------

const LUT_SIZE = 4096;

/** 256-entry sRGB decode over the u8 pixel domain (module constant — exact
 * per input byte, zero per-pixel powf). */
const SRGB_DECODE_LUT: Float64Array = (() => {
  const lut = new Float64Array(256);
  for (let i = 0; i < 256; i++) lut[i] = srgbToLinear(i / 255);
  return lut;
})();

function makeLut(f: (x: number) => number): Float64Array {
  const lut = new Float64Array(LUT_SIZE);
  for (let i = 0; i < LUT_SIZE; i++) lut[i] = f(i / (LUT_SIZE - 1));
  return lut;
}

function evalLut(lut: Float64Array, x: number): number {
  if (x <= 0) return lut[0];
  if (x >= 1) return lut[LUT_SIZE - 1];
  return lut[Math.round(x * (LUT_SIZE - 1))];
}

/** Inverse of `tonemapOperatorCurve`. Classic needs y < 1 (its range is
 * bounded); extended Reinhard and Hable are unbounded above, so their closed
 * form / bisection accept any y >= 0 (the y = 1 clamp edge resolves to the
 * curve's boundary input: the white point / 11.2). */
export function invertTonemapOperatorCurve(
  y: number,
  operator: TonemapOperatorId,
  whitePoint: number,
): number {
  switch (operator) {
    case "classic": {
      // y = x/(1+x)  =>  x = y/(1-y); y >= 1 is the range edge.
      const t = y < 0 ? 0 : y;
      return t >= 1 ? 1024 : t / (1 - t);
    }
    case "extended_reinhard": {
      // y = x(1 + x/w²)/(1+x)  =>  x² + w²(1-y)x − y·w² = 0 (positive root;
      // y = 1 solves exactly to x = w).
      const t = y < 0 ? 0 : y;
      const w2 = whitePoint * whitePoint;
      const b = w2 * (1 - t);
      return (-b + Math.sqrt(b * b + 4 * t * w2)) / 2;
    }
    case "filmic_hable": {
      if (y <= 0) return 0;
      const norm = hableCurve(11.2);
      let lo = 0;
      let hi = 1;
      while (hableCurve(hi) / norm < y && hi < 1e6) hi *= 2;
      for (let i = 0; i < 64; i++) {
        const mid = (lo + hi) / 2;
        if (hableCurve(mid) / norm < y) lo = mid;
        else hi = mid;
      }
      return (lo + hi) / 2;
    }
  }
}

/** Forward contrast S-curve, port of the `apply_contrast` closure (hdr.rs:1109). */
function applyContrast(v: number, contrast: number): number {
  if (Math.abs(contrast - 1) < 1e-6) return v;
  const c = clampF32(v, 0, 1);
  return c < 0.5 ? 0.5 * Math.pow(2 * c, contrast) : 1 - 0.5 * Math.pow(2 * (1 - c), contrast);
}

/** Inverse of the contrast S-curve on [0,1] (exact — the forward shape is a
 * monotone bijection of [0,1]). */
function invertContrast(y: number, contrast: number): number {
  if (Math.abs(contrast - 1) < 1e-6) return y;
  const c = clampF32(y, 0, 1);
  return c < 0.5
    ? 0.5 * Math.pow(2 * c, 1 / contrast)
    : 1 - 0.5 * Math.pow(2 * (1 - c), 1 / contrast);
}

/** Rec.709 luma weights (hdr.rs:1125). */
function luma(r: number, g: number, b: number): number {
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** Port of the engine's gamma finishing stage (hdr.rs:1131): skipped at 2.2. */
function applyGamma(v: number, gamma: number): number {
  if (Math.abs(gamma - 2.2) <= 1e-6) return v;
  return Math.pow(clampF32(v, 0, 1), 1 / (gamma / 2.2));
}

/** Inverse of the gamma stage (exact on the clamped domain). */
function invertGamma(v: number, gamma: number): number {
  if (Math.abs(gamma - 2.2) <= 1e-6) return v;
  return Math.pow(clampF32(v, 0, 1), gamma / 2.2);
}

/** Per-spec evaluation plan (LUTs built once per redraw). */
type StagePlan = {
  // Inverse of the baked full stack minus its exposure stage (which is a
  // pure linear factor undone separately): gamma⁻¹ LUT → saturation⁻¹
  // (cross-channel) → contrast⁻¹ → operator⁻¹.
  gammaInv: Float64Array | null;
  contrastInvOpInv: ((x: number) => number) | null;
  satInv: number;
  bakedExposure: number; // 2^E0 when a tonemap stage is baked, else 1
  // Forward current full stack: operator → contrast (direct, no powf in the
  // operators), then saturation (cross-channel), then gamma LUT.
  opContrast: ((x: number) => number) | null;
  gammaFwd: Float64Array | null;
  satFwd: number;
  pendingExposure: number; // 2^E1 when the current stack exists, else 1
};

function buildPlan(spec: StageSpec): StagePlan {
  const plan: StagePlan = {
    gammaInv: null,
    contrastInvOpInv: null,
    satInv: 1,
    bakedExposure: 1,
    opContrast: null,
    gammaFwd: null,
    satFwd: 1,
    pendingExposure: 1,
  };
  if (!spec.degraded && spec.base !== null) {
    if (spec.base.mode === "exposure_only") {
      plan.bakedExposure = Math.pow(2, spec.base.exposure);
    } else {
      const { contrast, saturation, gamma, operator, white_point } = spec.base;
      plan.gammaInv = makeLut((x) => invertGamma(x, gamma));
      plan.contrastInvOpInv = (x: number) =>
        invertTonemapOperatorCurve(invertContrast(x, contrast), operator, white_point);
      plan.satInv = saturation;
      plan.bakedExposure = Math.pow(2, spec.base.exposure);
    }
  }
  if (spec.current !== null) {
    if (spec.current.mode === "exposure_only") {
      plan.pendingExposure = Math.pow(2, spec.current.exposure);
    } else {
      const { exposure, contrast, saturation, gamma, operator, white_point } = spec.current;
      plan.opContrast = (x: number) =>
        applyContrast(
          tonemapOperatorCurve(Math.max(0, x * Math.pow(2, exposure)), operator, white_point),
          contrast,
        );
      plan.gammaFwd = Math.abs(gamma - 2.2) <= 1e-6 ? null : makeLut((x) => applyGamma(x, gamma));
      plan.satFwd = saturation;
      // The current exposure stage folds into opContrast (it precedes the
      // operator in the forward stack, hdr.rs:1096).
    }
  }
  return plan;
}

/**
 * Apply one computed stage delta over a decoded RGBA8 preview bitmap.
 * Single pass, deterministic, no allocation; `src` is never written (the
 * result lands in `dst`) so the decoded frame cache stays pristine
 * (restoration = stop drawing the overlay).
 *
 * Flow per pixel (engine order, see the module header): sRGB-decode →
 * un-tonemap the baked stack (exposure stage included) → scene-linear
 * white-balance delta → re-apply the current stack (exposure stage included)
 * → PE display exposure → sRGB-encode.
 */
export function applyPhotometricStages(
  src: Uint8ClampedArray,
  dst: Uint8ClampedArray,
  width: number,
  height: number,
  spec: StageSpec,
): void {
  const plan = buildPlan(spec);
  const inverseActive = plan.gammaInv !== null || plan.bakedExposure !== 1;
  const [kr, kg, kb] = spec.wbDelta;
  const wbActive = kr !== 1 || kg !== 1 || kb !== 1;
  const invBaked = 1 / plan.bakedExposure;
  const hasDisplay = spec.displayExposureScale !== 1;
  const display = spec.displayExposureScale;

  const n = width * height * 4;
  for (let i = 0; i < n; i += 4) {
    // 1. sRGB-decode (u8-domain LUT).
    let r = SRGB_DECODE_LUT[src[i]];
    let g = SRGB_DECODE_LUT[src[i + 1]];
    let b = SRGB_DECODE_LUT[src[i + 2]];

    // 2. Un-tonemap the baked stack (skipped entirely in the degraded mode —
    // the forward-only approximation treats the frame as scene-linear).
    // Inverse stage order mirrors the forward stack (gamma⁻¹ → saturation⁻¹
    // → contrast⁻¹ → operator⁻¹), and the exposure undo lands last: in the
    // forward stack 2^E0 multiplies INSIDE the operator's argument, so it
    // surfaces at the operator inverse's output (linear, commutes with the
    // subsequent scene-linear delta).
    if (plan.gammaInv !== null) {
      r = evalLut(plan.gammaInv, r);
      g = evalLut(plan.gammaInv, g);
      b = evalLut(plan.gammaInv, b);
      // Saturation inverse (cross-channel; exact for sat > 0 — the degraded
      // path never reaches here): the luma of the saturated output equals
      // the luma of its input, so x = L + (y − L)/sat.
      if (plan.satInv !== 1) {
        const l = luma(r, g, b);
        const scale = 1 / plan.satInv;
        r = l + (r - l) * scale;
        g = l + (g - l) * scale;
        b = l + (b - l) * scale;
      }
      const undo = plan.contrastInvOpInv!;
      r = undo(r);
      g = undo(g);
      b = undo(b);
    }
    if (inverseActive) {
      r *= invBaked;
      g *= invBaked;
      b *= invBaked;
    }

    // 3. Scene-linear white-balance delta.
    if (wbActive) {
      r *= kr;
      g *= kg;
      b *= kb;
    }

    // 4. Re-apply the current stack.
    if (plan.opContrast !== null) {
      const fwd = plan.opContrast;
      r = fwd(r);
      g = fwd(g);
      b = fwd(b);
      if (plan.satFwd !== 1) {
        const l = luma(r, g, b);
        r = l + plan.satFwd * (r - l);
        g = l + plan.satFwd * (g - l);
        b = l + plan.satFwd * (b - l);
      }
      if (plan.gammaFwd !== null) {
        r = evalLut(plan.gammaFwd, r);
        g = evalLut(plan.gammaFwd, g);
        b = evalLut(plan.gammaFwd, b);
      }
    } else if (plan.pendingExposure !== 1) {
      r *= plan.pendingExposure;
      g *= plan.pendingExposure;
      b *= plan.pendingExposure;
    }

    // 5. PE display exposure (last, linear, pre-encode — the live renderer's
    // u_exposure_scale slot) and sRGB-encode.
    if (hasDisplay) {
      r *= display;
      g *= display;
      b *= display;
    }
    dst[i] = encodeU8(r);
    dst[i + 1] = encodeU8(g);
    dst[i + 2] = encodeU8(b);
    dst[i + 3] = src[i + 3];
  }
}

/** Port of `linear_f32_to_srgb_u8` (color/transfer.rs:19): clamp, sRGB
 * encode, round, clamp. */
function encodeU8(v: number): number {
  const x = v < 0 ? 0 : v > 1 ? 1 : v;
  const y = linearToSrgb(x);
  const out = Math.round(y * 255);
  return out < 0 ? 0 : out > 255 ? 255 : out;
}
