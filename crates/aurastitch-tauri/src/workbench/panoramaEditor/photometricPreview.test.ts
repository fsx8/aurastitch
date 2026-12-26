/**
 * vitest ground truth for the ported photometric preview
 * math (`photometricPreview.ts`). Numeric expectations were captured from the
 * Rust engine itself (scratch harness over `aurastitch-core`: `hdr.rs`
 * tonemap/sRGB functions and `photometric/white_balance.rs::kelvin_to_rgb_gains`,
 * f32 printed at 1e-9) — the tolerances absorb the engine's f32 rounding.
 */

import { describe, expect, it } from "vite-plus/test";
import {
  ENGINE_TONEMAP_DEFAULTS,
  ENGINE_WB_NEUTRAL,
  applyPhotometricStages,
  computeStageSpec,
  effectiveTonemap,
  effectiveWb,
  hableCurve,
  invertTonemapOperatorCurve,
  kelvinToRgbGains,
  linearToSrgb,
  sanitizeTonemap,
  srgbToLinear,
  stageStateFromProject,
  stageStateIsActive,
  tonemapOperatorCurve,
  type StageState,
  type TonemapSettings,
} from "./photometricPreview";

/** f32-printed engine values tolerate ~1e-6 relative drift against f64 JS. */
function expectClose(actual: number, expected: number, epsilon = 2e-6): void {
  expect(Math.abs(actual - expected)).toBeLessThanOrEqual(epsilon);
}

describe("kelvinToRgbGains (port of white_balance.rs:73)", () => {
  // Ground truth: engine `kelvin_to_rgb_gains` on the exact inputs.
  const CASES: Array<[number, number, [number, number, number]]> = [
    [5500, 0, [1.0, 0.855153024, 0.738999367]],
    [6500, 0, [1.0, 0.992338538, 0.957722902]],
    [3000, 0, [1.0, 0.448986351, 0.157020494]],
    [10000, 0, [0.597014904, 0.708803415, 1.0]],
    [6500, 0.1, [0.870304167, 1.0, 0.83351022]],
    [6500, -0.1, [1.0, 0.850575924, 0.957722962]],
    [5002, 0.1, [1.0, 0.905641615, 0.625342488]],
    [40000, 1, [0.160486892, 1.0, 0.503293216]],
    [1000, -1, [1.0, 0.0, 0.0]],
    [2000, 0, [1.0, 0.254377127, 0.001661585]],
    [12000, 0, [0.530128956, 0.662630379, 1.0]],
  ];

  for (const [kelvin, tint, expected] of CASES) {
    it(`matches the engine for kelvin ${kelvin} tint ${tint}`, () => {
      const [r, g, b] = kelvinToRgbGains(kelvin, tint);
      expectClose(r, expected[0]);
      expectClose(g, expected[1]);
      expectClose(b, expected[2]);
    });
  }

  it("reproduces the engine's Rust unit-test relations", () => {
    // white_balance.rs tests: 6500K ~ neutral (epsilon 0.05); 3000K warm
    // (r = 1, b < 1); 10000K cool (b = 1, r < 1); tint pushes green.
    const [r6500, g6500, b6500] = kelvinToRgbGains(6500, 0);
    expect(Math.abs(r6500 - 1)).toBeLessThan(0.05);
    expect(Math.abs(g6500 - 1)).toBeLessThan(0.05);
    expect(Math.abs(b6500 - 1)).toBeLessThan(0.05);
    const [, , b3000] = kelvinToRgbGains(3000, 0);
    expect(b3000).toBeLessThan(1);
    const [r10000, , b10000] = kelvinToRgbGains(10000, 0);
    expect(r10000).toBeLessThan(1);
    expect(b10000).toBeGreaterThan(r10000);
    const [rPos, gPos, bPos] = kelvinToRgbGains(6500, 0.1);
    expectClose(gPos, 1, 1e-3);
    expect(rPos).toBeLessThan(1);
    expect(bPos).toBeLessThan(1);
  });

  it("preserves as-shot colors and leaves temperature alone for tint-only changes", () => {
    expect(kelvinToRgbGains(0, 0)).toEqual([1, 1, 1]);
    const [r, g, b] = kelvinToRgbGains(0, 0.2);
    expect(g).toBe(1);
    expect(r).toBeLessThan(1);
    expect(r).toBe(b);
  });
});

describe("tonemap operator curves (port of hdr.rs:1079)", () => {
  // Ground truth: engine `apply_tonemap_to_pixel_with_mode` with exposure 0,
  // contrast 1, saturation 1, gamma 2.2 (identity finishing stages) — the
  // output is the raw operator curve value.
  it("classic: v/(1+v)", () => {
    const expected: Array<[number, number]> = [
      [0, 0.0],
      [0.25, 0.2],
      [1, 0.5],
      [2, 0.666666687],
      [4, 0.8],
      [11.2, 0.918032765],
    ];
    for (const [v, e] of expected) expectClose(tonemapOperatorCurve(v, "classic", 4), e);
  });

  it("extended_reinhard: v(1+v/white²)/(1+v), white maps to 1.0", () => {
    const expected: Array<[number, number]> = [
      [0, 0.0],
      [0.25, 0.203125],
      [1, 0.53125],
      [2, 0.75],
      [4, 1.0],
      [11.2, 1.560655832],
    ];
    for (const [v, e] of expected) expectClose(tonemapOperatorCurve(v, "extended_reinhard", 4), e);
  });

  it("filmic_hable: hable(v)/hable(11.2) with the published constants", () => {
    expectClose(hableCurve(11.2), 0.725129366);
    const expected: Array<[number, number]> = [
      [0, 0.0], // engine f32 prints 1e-8 rounding noise here
      [0.25, 0.091642007],
      [1, 0.304300576],
      [2, 0.492918581],
      [4, 0.71323806],
      [11.2, 1.0],
    ];
    for (const [v, e] of expected) expectClose(tonemapOperatorCurve(v, "filmic_hable", 4), e, 1e-6);
  });

  it("clamps negative inputs to zero before the curve (hdr.rs:1080)", () => {
    expect(tonemapOperatorCurve(-1, "classic", 4)).toBe(0);
    expect(tonemapOperatorCurve(-0.5, "extended_reinhard", 4)).toBe(0);
    expect(tonemapOperatorCurve(-3, "filmic_hable", 4)).toBe(0);
  });
});

describe("invertTonemapOperatorCurve (analytic inverses)", () => {
  const SAMPLES = [0, 0.01, 0.05, 0.25, 0.5, 1, 2, 4, 8, 11.2];

  it("round-trips classic exactly", () => {
    for (const x of SAMPLES) {
      const y = tonemapOperatorCurve(x, "classic", 4);
      expect(invertTonemapOperatorCurve(y, "classic", 4)).toBeCloseTo(x, 6);
    }
  });

  it("round-trips extended_reinhard exactly", () => {
    for (const x of SAMPLES) {
      const y = tonemapOperatorCurve(x, "extended_reinhard", 4);
      expect(invertTonemapOperatorCurve(y, "extended_reinhard", 4)).toBeCloseTo(x, 6);
    }
  });

  it("round-trips filmic_hable via bisection", () => {
    for (const x of SAMPLES) {
      const y = tonemapOperatorCurve(x, "filmic_hable", 4);
      expect(invertTonemapOperatorCurve(y, "filmic_hable", 4)).toBeCloseTo(x, 6);
    }
  });

  it("resolves the clamp edges to their boundary values", () => {
    expect(invertTonemapOperatorCurve(1, "classic", 4)).toBe(1024);
    expect(invertTonemapOperatorCurve(1, "extended_reinhard", 4)).toBe(4);
    expect(invertTonemapOperatorCurve(1, "filmic_hable", 4)).toBeCloseTo(11.2, 6);
    expect(invertTonemapOperatorCurve(0, "classic", 4)).toBe(0);
    expect(invertTonemapOperatorCurve(0, "filmic_hable", 4)).toBe(0);
  });
});

describe("sRGB transfer (port of hdr.rs:745/753)", () => {
  it("srgb_to_linear matches the engine", () => {
    expect(srgbToLinear(0)).toBe(0);
    expectClose(srgbToLinear(0.04045), 0.003130805);
    expectClose(srgbToLinear(0.5), 0.214041144);
    expectClose(srgbToLinear(1), 1.0);
  });

  it("linear_to_srgb matches the engine", () => {
    expect(linearToSrgb(0)).toBe(0);
    expectClose(linearToSrgb(0.0031308), 0.040449936);
    expectClose(linearToSrgb(0.5), 0.735356927);
    expectClose(linearToSrgb(1), 1.0, 1e-6); // engine f32 prints 0.999999940
  });
});

describe("sanitizeTonemap (port of ToneMapParams::sanitized, hdr.rs:641)", () => {
  it("defaults to the serde defaults", () => {
    expect(sanitizeTonemap(null)).toEqual({ mode: "full", ...ENGINE_TONEMAP_DEFAULTS });
  });

  it("clamps into the documented engine ranges", () => {
    // The engine clamps contrast to [0.1, 4]: the B1 display-shape 0 reads as
    // 0.1 (verified against the engine: contrast 0 + gamma 1 on 0.5 linear
    // prints 0.199064553, which is classic(0.5) shaped by 0.1 then ^2.2).
    const s = sanitizeTonemap({
      exposure: -99,
      contrast: 0,
      saturation: 99,
      gamma: 0.1,
      white_point: 9999,
    });
    expect(s.exposure).toBe(-10);
    expect(s.contrast).toBe(0.1);
    expect(s.saturation).toBe(4);
    expect(s.gamma).toBe(0.5);
    expect(s.white_point).toBe(100);
  });

  it("replaces non-finite values with defaults", () => {
    const s = sanitizeTonemap({
      exposure: Number.NaN,
      contrast: Number.POSITIVE_INFINITY,
      saturation: 1,
      gamma: 2.2,
    });
    expect(s.exposure).toBe(0);
    expect(s.contrast).toBe(1);
  });
});

describe("effectiveTonemap (engine preview policy mirror)", () => {
  it("is null outside merge_to_hdr (tonemap_from_project, pipeline lib.rs:6478)", () => {
    expect(effectiveTonemap("none", undefined, undefined)).toBeNull();
    expect(
      effectiveTonemap(
        "exposure_fusion",
        { exposure: 1, contrast: 1, saturation: 1, gamma: 2.2 },
        undefined,
      ),
    ).toBeNull();
    expect(effectiveTonemap(undefined, undefined, undefined)).toBeNull();
  });

  it("is the full sanitized stack under display-referred preview", () => {
    const tm = effectiveTonemap(
      "merge_to_hdr",
      { exposure: 0.5, contrast: 1.2, saturation: 1, gamma: 2.2 },
      undefined,
    );
    expect(tm).toEqual({
      mode: "full",
      exposure: 0.5,
      contrast: 1.2,
      saturation: 1,
      gamma: 2.2,
      operator: "classic",
      white_point: 4,
    });
  });

  it("degrades to ExposureOnly under the true-HDR preview mode (lib.rs:6494)", () => {
    const tm = effectiveTonemap(
      "merge_to_hdr",
      { exposure: 1.5, contrast: 2, saturation: 0.5, gamma: 1, operator: "filmic_hable" },
      "true_hdr",
    );
    // hdr.rs:1097 — ExposureOnly stops after the exposure stage.
    expect(tm).toEqual({ mode: "exposure_only", exposure: 1.5 });
  });
});

describe("stageStateFromProject / stageStateIsActive", () => {
  it("serde defaults for absent fields; fresh projects are inactive", () => {
    const state = stageStateFromProject({}, undefined);
    expect(state.wb).toEqual(ENGINE_WB_NEUTRAL);
    expect(state.tm).toBeNull();
    expect(stageStateIsActive(state)).toBe(false);
  });

  it("the legacy 0/0 as-shot encoding counts as neutral/inactive", () => {
    expect(stageStateIsActive(stageStateFromProject({ wb_kelvin: 0, wb_tint: 0 }, undefined))).toBe(
      false,
    );
  });

  it("manual WB and merge_to_hdr activate the stages", () => {
    expect(
      stageStateIsActive(stageStateFromProject({ wb_kelvin: 3000, wb_tint: 0 }, undefined)),
    ).toBe(true);
    expect(
      stageStateIsActive(stageStateFromProject({ hdr_workflow: "merge_to_hdr" }, undefined)),
    ).toBe(true);
    const state = stageStateFromProject({ hdr_workflow: "merge_to_hdr" }, "true_hdr");
    expect(state.tm).toEqual({ mode: "exposure_only", exposure: 0 });
  });

  it("effectiveWb keeps explicit values untouched", () => {
    expect(effectiveWb({ wb_kelvin: 5002, wb_tint: 0.1 })).toEqual({ kelvin: 5002, tint: 0.1 });
  });
});

describe("computeStageSpec (delta construction)", () => {
  const NEUTRAL: StageState = { wb: { kelvin: 5500, tint: 0 }, tm: null };

  it("returns null when nothing changed", () => {
    expect(computeStageSpec(NEUTRAL, NEUTRAL, 1)).toBeNull();
    const hdr: StageState = {
      wb: { kelvin: 3000, tint: 0.1 },
      tm: effectiveTonemap("merge_to_hdr", undefined, undefined),
    };
    expect(computeStageSpec(hdr, hdr, 1)).toBeNull();
  });

  it("builds the exact linear WB gain ratio", () => {
    const cur: StageState = { wb: { kelvin: 3000, tint: 0 }, tm: null };
    const spec = computeStageSpec(cur, NEUTRAL, 1);
    expect(spec).not.toBeNull();
    const gc = kelvinToRgbGains(3000, 0);
    const gb = kelvinToRgbGains(5500, 0);
    expect(spec!.wbDelta[0]).toBeCloseTo(gc[0] / gb[0], 12);
    expect(spec!.wbDelta[1]).toBeCloseTo(gc[1] / gb[1], 12);
    expect(spec!.wbDelta[2]).toBeCloseTo(gc[2] / gb[2], 12);
    expect(spec!.degraded).toBe(false);
    expect(spec!.base).toBeNull();
    expect(spec!.current).toBeNull();
  });

  it("applies manual gains over an as-shot preview frame", () => {
    const base: StageState = { wb: { kelvin: 0, tint: 0 }, tm: null };
    const cur: StageState = { wb: { kelvin: 6500, tint: 0 }, tm: null };
    const spec = computeStageSpec(cur, base, 1);
    expect(spec!.wbDelta).toEqual(kelvinToRgbGains(6500, 0));
  });

  it("flags the degraded forward-only path for a saturation-0 base", () => {
    const baseTm = sanitizeTonemap({
      exposure: 0,
      contrast: 1,
      saturation: 0,
      gamma: 2.2,
      operator: "classic",
    });
    const base: StageState = { wb: { kelvin: 5500, tint: 0 }, tm: baseTm };
    const cur: StageState = {
      wb: { kelvin: 5500, tint: 0 },
      tm: sanitizeTonemap({ exposure: 1, contrast: 1, saturation: 1, gamma: 2.2 }),
    };
    const spec = computeStageSpec(cur, base, 1);
    expect(spec!.degraded).toBe(true);
  });

  it("carries the display exposure through untouched", () => {
    const cur: StageState = { wb: { kelvin: 4000, tint: 0 }, tm: null };
    expect(computeStageSpec(cur, NEUTRAL, 2)!.displayExposureScale).toBe(2);
  });
});

// ---------------------------------------------------------------------------
// Stage application over synthetic pixels.
// ---------------------------------------------------------------------------

/** 1x1 helper: apply and return the u8 triple. */
function apply1(
  src: [number, number, number],
  spec: NonNullable<ReturnType<typeof computeStageSpec>>,
): [number, number, number] {
  const s = new Uint8ClampedArray([src[0], src[1], src[2], 255]);
  const d = new Uint8ClampedArray(4);
  applyPhotometricStages(s, d, 1, 1, spec);
  return [d[0], d[1], d[2]];
}

function wbSpec(curK: number, curT: number, baseK: number, baseT: number, display = 1) {
  return computeStageSpec(
    { wb: { kelvin: curK, tint: curT }, tm: null },
    { wb: { kelvin: baseK, tint: baseT }, tm: null },
    display,
  )!;
}

describe("applyPhotometricStages (synthetic pixels)", () => {
  it("never writes the source bitmap (restoration contract)", () => {
    const src = new Uint8ClampedArray([100, 120, 140, 200]);
    const copy = Uint8ClampedArray.from(src);
    const dst = new Uint8ClampedArray(4);
    applyPhotometricStages(src, dst, 1, 1, wbSpec(3000, 0, 5500, 0));
    expect(Array.from(src)).toEqual(Array.from(copy));
    expect(dst[3]).toBe(200); // alpha preserved
  });

  it("applies the WB delta as a pure linear gain ratio (no tonemap baked)", () => {
    // 3000 K and 5500 K both normalize red to 1 → the red delta is exactly 1;
    // green/blue deltas follow the gain ratios (warm shift).
    const lin = srgbToLinear(128 / 255);
    const [r, g, b] = apply1([128, 128, 128], wbSpec(3000, 0, 5500, 0));
    const gc = kelvinToRgbGains(3000, 0);
    const gb = kelvinToRgbGains(5500, 0);
    expect(gc[0]).toBe(1);
    expect(gb[0]).toBe(1);
    expect(r).toBe(128);
    expect(g).toBe(Math.round(linearToSrgb(Math.min(1, lin * (gc[1] / gb[1]))) * 255));
    expect(b).toBe(Math.round(linearToSrgb(Math.min(1, lin * (gc[2] / gb[2]))) * 255));
  });

  it("is identity when only the unchanged state repeats (caller skips via null)", () => {
    // A same-WB delta is identity by construction — computeStageSpec returns
    // null and the canvas leaves the raw frame untouched (tested above).
    expect(
      computeStageSpec(
        { wb: { kelvin: 6500, tint: 0.05 }, tm: null },
        { wb: { kelvin: 6500, tint: 0.05 }, tm: null },
        1,
      ),
    ).toBeNull();
  });

  it("round-trips a full tonemap chain (inverse then forward restores the frame)", () => {
    const tm = (overrides: Partial<TonemapSettings>) =>
      sanitizeTonemap({
        exposure: 0,
        contrast: 1.3,
        saturation: 1.2,
        gamma: 1.8,
        operator: "classic",
        ...overrides,
      });
    const withTm: StageState = { wb: { kelvin: 5500, tint: 0 }, tm: tm({}) };
    const noTm: StageState = { wb: { kelvin: 5500, tint: 0 }, tm: null };
    // Three RGBA pixels; channels stay off the 8-bit floor (a baked channel
    // crushed to 0 loses its information — the documented quantization limit).
    const src = new Uint8ClampedArray([64, 128, 192, 255, 60, 96, 160, 255, 224, 200, 120, 255]);
    // Bake: apply the stack over a raw frame (current = T over base = none);
    // restore: strip it again (current = none over base = T). T⁻¹ ∘ T must
    // be the frame up to 8-bit quantization and the engine's own clamp edges.
    const baked = new Uint8ClampedArray(src.length);
    applyPhotometricStages(src, baked, 3, 1, computeStageSpec(withTm, noTm, 1)!);
    const back = new Uint8ClampedArray(src.length);
    applyPhotometricStages(baked, back, 3, 1, computeStageSpec(noTm, withTm, 1)!);
    for (let i = 0; i < src.length; i++) {
      expect(Math.abs(back[i] - src[i])).toBeLessThanOrEqual(2);
    }
  });

  it("round-trips extended_reinhard and filmic_hable chains", () => {
    for (const operator of ["extended_reinhard", "filmic_hable"] as const) {
      const withTm: StageState = {
        wb: { kelvin: 5500, tint: 0 },
        tm: sanitizeTonemap({
          exposure: 0.5,
          contrast: 1.5,
          saturation: 1.1,
          gamma: 2,
          operator,
          white_point: 4,
        }),
      };
      const noTm: StageState = { wb: { kelvin: 5500, tint: 0 }, tm: null };
      const src = new Uint8ClampedArray([80, 128, 176, 255]);
      const baked = new Uint8ClampedArray(4);
      applyPhotometricStages(src, baked, 4, 1, computeStageSpec(withTm, noTm, 1)!);
      const back = new Uint8ClampedArray(4);
      applyPhotometricStages(baked, back, 4, 1, computeStageSpec(noTm, withTm, 1)!);
      for (let i = 0; i < 4; i++) {
        expect(Math.abs(back[i] - src[i])).toBeLessThanOrEqual(3);
      }
    }
  });

  it("exposure-only stages (true-HDR preview) fold linearly", () => {
    const base: StageState = {
      wb: { kelvin: 5500, tint: 0 },
      tm: { mode: "exposure_only", exposure: 1 },
    };
    const cur: StageState = {
      wb: { kelvin: 5500, tint: 0 },
      tm: { mode: "exposure_only", exposure: 2 },
    };
    // 2^1 baked, pending 2^2 → net linear ×2 — identical to the pure-WB path
    // shape; gray 100 must brighten.
    const [r, g, b] = apply1([100, 100, 100], computeStageSpec(cur, base, 1)!);
    const lin = srgbToLinear(100 / 255);
    const expected = Math.round(linearToSrgb(Math.min(1, lin * 2)) * 255);
    expect(r).toBe(expected);
    expect(g).toBe(expected);
    expect(b).toBe(expected);
  });

  it("degrades to the forward-only approximation when the base saturation is 0", () => {
    const baseTm = sanitizeTonemap({
      exposure: 0.5,
      contrast: 1,
      saturation: 0,
      gamma: 2.2,
      operator: "classic",
    });
    const base: StageState = { wb: { kelvin: 5500, tint: 0 }, tm: baseTm };
    const cur: StageState = {
      wb: { kelvin: 5500, tint: 0 },
      tm: { mode: "exposure_only", exposure: 0 },
    };
    const spec = computeStageSpec(cur, base, 1)!;
    expect(spec.degraded).toBe(true);
    // Degraded output = the current exposure_only stage over the raw frame.
    const [r, g, b] = apply1([120, 120, 120], spec);
    const lin = srgbToLinear(120 / 255);
    // exposure 0 → 2^0 = 1 → but base exposure 0.5 baked and NOT undone:
    // forward applies 2^0 = 1 → output stays the frame (identity encode).
    expect(r).toBe(Math.round(linearToSrgb(lin) * 255));
    expect([r, g, b].every((v) => v === r)).toBe(true);
  });

  it("rides the PE display exposure last, in linear light", () => {
    const lin = srgbToLinear(128 / 255);
    // A tiny tint delta keeps the spec non-null with ~identity gains, so the
    // visible change is the display exposure alone: 2x in linear light (the
    // u_exposure_scale slot), applied AFTER the (identity) photometric delta.
    const gc = kelvinToRgbGains(6500, 0.01);
    const gb = kelvinToRgbGains(6500, 0);
    const withDisplay = apply1([128, 128, 128], wbSpec(6500, 0.01, 6500, 0, 2));
    expect(withDisplay[0]).toBe(
      Math.round(linearToSrgb(Math.min(1, lin * 2 * (gc[0] / gb[0]))) * 255),
    );
    expect(withDisplay[1]).toBe(
      Math.round(linearToSrgb(Math.min(1, lin * 2 * (gc[1] / gb[1]))) * 255),
    );
  });
});
