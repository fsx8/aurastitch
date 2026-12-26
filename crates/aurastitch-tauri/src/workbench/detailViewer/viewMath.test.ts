/**
 * Unit tests for the Detail Viewer virtual-camera math.
 *
 * The chain is built from the PE renderer's projection port (pinned to the
 * engine by its own fixtures); these tests pin the Detail Viewer semantics on
 * top: the diagonal-FoV → horizontal-FoV relation, where (yaw, pitch) look on
 * the equirect, the yaw wrap/clamps, and the sampler's determinism.
 */

import { describe, expect, it } from "vitest";
import {
  clampFovDeg,
  clampPitchDeg,
  DV_DEFAULT_VIEW,
  DV_FOV_MAX,
  DV_FOV_MIN,
  DV_PITCH_MAX,
  DV_PITCH_MIN,
  DV_YAW_MAX,
  DV_YAW_MIN,
  equirectUvForViewPixel,
  horizontalFovFromDiagonalDeg,
  normalizeDvView,
  renderRectilinearView,
  wrapYawDeg,
} from "./viewMath";

/** Source equirect dims used across the uv tests (any dims work; the
 * spherical inverse is resolution-independent in normalized space). */
const SRC_W = 200;
const SRC_H = 100;
const OUT_W = 100;
const OUT_H = 50;

function centerUv(yawDeg: number, pitchDeg: number, fovDeg = 50): [number, number] {
  const uv = equirectUvForViewPixel(
    { yawDeg, pitchDeg, fovDeg },
    OUT_W,
    OUT_H,
    (OUT_W - 1) / 2,
    (OUT_H - 1) / 2,
    SRC_W,
    SRC_H
  );
  expect(uv).not.toBeNull();
  return uv as [number, number];
}

describe("horizontalFovFromDiagonalDeg", () => {
  it("splits the diagonal FoV evenly on a square canvas (hFoV is the narrower half-diagonal)", () => {
    // tanHalfH = tanHalfDiag/√2 on a square canvas — the horizontal FoV is
    // strictly narrower than the diagonal (they only coincide degenerately).
    const expected =
      2 * Math.atan(Math.tan((50 * Math.PI) / 360) / Math.SQRT2) * (180 / Math.PI);
    expect(horizontalFovFromDiagonalDeg(50, 256, 256)).toBeCloseTo(expected, 9);
    expect(horizontalFovFromDiagonalDeg(50, 256, 256)).toBeLessThan(50);
  });

  it("splits the diagonal frustum by aspect (tanHalfH² + tanHalfV² = tan(fov/2)²)", () => {
    const fov = 70;
    const w = 640;
    const h = 320;
    const hfov = horizontalFovFromDiagonalDeg(fov, w, h);
    const tanHalfH = Math.tan((hfov * Math.PI) / 360);
    const tanHalfV = tanHalfH * (h / w);
    expect(Math.hypot(tanHalfH, tanHalfV)).toBeCloseTo(Math.tan((fov * Math.PI) / 360), 9);
    // A wider canvas has a larger horizontal share of the same diagonal.
    expect(hfov).toBeGreaterThan(fov / Math.SQRT2);
  });
});

describe("equirectUvForViewPixel", () => {
  it("looks at the equirect center for the default view", () => {
    const [u, v] = centerUv(0, 0);
    expect(u).toBeCloseTo(0.5, 9);
    expect(v).toBeCloseTo(0.5, 9);
  });

  it("yaw +90° looks toward u 0.25 (engine convention: the same sign the pipeline's perspective detail view aims with)", () => {
    const [u, v] = centerUv(90, 0);
    expect(u).toBeCloseTo(0.25, 9);
    expect(v).toBeCloseTo(0.5, 9);
  });

  it("yaw −90° looks toward u 0.75", () => {
    const [u, v] = centerUv(-90, 0);
    expect(u).toBeCloseTo(0.75, 9);
    expect(v).toBeCloseTo(0.5, 9);
  });

  it("yaw wraps across the seam (350° ≡ −10°, and −yaw is the looked-at longitude)", () => {
    const [u] = centerUv(350, 0);
    expect(u).toBeCloseTo(0.5 + 10 / 360, 9);
    const [u2] = centerUv(-10, 0);
    expect(u2).toBeCloseTo(0.5 + 10 / 360, 9);
  });

  it("pitch +90° looks at the zenith (v 0)", () => {
    const [u, v] = centerUv(0, 90);
    expect(u).toBeCloseTo(0.5, 9);
    expect(v).toBeCloseTo(0, 9);
  });

  it("pitch −45° looks at v 0.75", () => {
    const [, v] = centerUv(0, -45);
    expect(v).toBeCloseTo(0.75, 9);
  });

  it("a wider diagonal FoV widens the sampled window (edges map outside the center column)", () => {
    const near = equirectUvForViewPixel(
      { yawDeg: 0, pitchDeg: 0, fovDeg: 10 },
      OUT_W,
      OUT_H,
      0,
      (OUT_H - 1) / 2,
      SRC_W,
      SRC_H
    ) as [number, number];
    const wide = equirectUvForViewPixel(
      { yawDeg: 0, pitchDeg: 0, fovDeg: 90 },
      OUT_W,
      OUT_H,
      0,
      (OUT_H - 1) / 2,
      SRC_W,
      SRC_H
    ) as [number, number];
    // Left edge of the view: lower u for both, but the wide view reaches further.
    expect(near[0]).toBeLessThan(0.5);
    expect(wide[0]).toBeLessThan(near[0]);
  });
});

describe("clamps + wrap", () => {
  it("wrapYawDeg stays continuous across ±180", () => {
    expect(wrapYawDeg(0)).toBe(0);
    expect(wrapYawDeg(180)).toBe(180);
    expect(wrapYawDeg(185)).toBe(-175);
    expect(wrapYawDeg(-185)).toBe(175);
    expect(wrapYawDeg(360)).toBe(0);
    expect(wrapYawDeg(-180)).toBe(180);
  });

  it("pitch and FoV clamp into their ranges", () => {
    expect(clampPitchDeg(91)).toBe(DV_PITCH_MAX);
    expect(clampPitchDeg(-91)).toBe(DV_PITCH_MIN);
    expect(clampFovDeg(0)).toBe(DV_FOV_MIN);
    expect(clampFovDeg(999)).toBe(DV_FOV_MAX);
    expect(clampFovDeg(50)).toBe(50);
  });

  it("normalizeDvView applies every axis", () => {
    expect(normalizeDvView({ yawDeg: 540, pitchDeg: 120, fovDeg: -3 })).toEqual({
      yawDeg: wrapYawDeg(540),
      pitchDeg: DV_PITCH_MAX,
      fovDeg: DV_FOV_MIN,
    });
    expect(DV_DEFAULT_VIEW).toEqual({ yawDeg: 0, pitchDeg: 0, fovDeg: 50 });
    expect(DV_YAW_MIN).toBe(-180);
    expect(DV_YAW_MAX).toBe(180);
  });
});

describe("renderRectilinearView", () => {
  /** 5×5 source: pixel (x, y) → gray value 10·(5y + x), opaque. */
  function gradientSource(): { data: Uint8ClampedArray; width: number; height: number } {
    const width = 5;
    const height = 5;
    const data = new Uint8ClampedArray(width * height * 4);
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        const o = (y * width + x) * 4;
        data[o] = 10 * (5 * y + x);
        data[o + 1] = data[o];
        data[o + 2] = data[o];
        data[o + 3] = 255;
      }
    }
    return { data, width, height };
  }

  it("maps the view center onto the source center texel exactly (odd dims)", () => {
    const source = gradientSource();
    const target = new Uint8ClampedArray(5 * 5 * 4);
    renderRectilinearView(
      target,
      5,
      5,
      source.data,
      source.width,
      source.height,
      DV_DEFAULT_VIEW
    );
    const center = (2 * 5 + 2) * 4;
    // uv (0.5, 0.5) × (sw−1) = (2, 2) exactly → no interpolation blur.
    expect(target[center]).toBe(source.data[(2 * 5 + 2) * 4]);
    expect(target[center + 3]).toBe(255);
  });

  it("is deterministic and reacts to yaw", () => {
    const source = gradientSource();
    const a = new Uint8ClampedArray(9 * 9 * 4);
    const b = new Uint8ClampedArray(9 * 9 * 4);
    const c = new Uint8ClampedArray(9 * 9 * 4);
    renderRectilinearView(a, 9, 9, source.data, 5, 5, { yawDeg: 0, pitchDeg: 0, fovDeg: 60 });
    renderRectilinearView(b, 9, 9, source.data, 5, 5, { yawDeg: 0, pitchDeg: 0, fovDeg: 60 });
    renderRectilinearView(c, 9, 9, source.data, 5, 5, { yawDeg: 90, pitchDeg: 0, fovDeg: 60 });
    expect(Array.from(a)).toEqual(Array.from(b));
    expect(Array.from(a)).not.toEqual(Array.from(c));
  });

  it("falls back to the opaque background fill without source pixels", () => {
    const target = new Uint8ClampedArray(3 * 3 * 4);
    renderRectilinearView(target, 3, 3, null, 0, 0, DV_DEFAULT_VIEW);
    for (let o = 0; o < target.length; o += 4) {
      expect(Array.from(target.slice(o, o + 4))).toEqual([47, 47, 47, 255]);
    }
  });
});
