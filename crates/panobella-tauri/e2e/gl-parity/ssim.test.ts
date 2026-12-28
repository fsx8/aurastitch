/**
 * Unit tests for the GL-parity metrics: the util must score
 * identical images 1, graded noise near 1, and structural shifts clearly
 * below 1 — otherwise the fixture gate would be blind. Pure Node: runs in the
 * chromium/webkit Playwright projects (no page needed).
 */
import { expect, test } from "@playwright/test";
import { channelDelta, ssimGrayscale, type RgbaImage } from "./ssim";

function solid(width: number, height: number, rgb: [number, number, number]): RgbaImage {
  const data = new Uint8Array(width * height * 4);
  for (let p = 0; p < width * height; p++) {
    data[p * 4] = rgb[0];
    data[p * 4 + 1] = rgb[1];
    data[p * 4 + 2] = rgb[2];
    data[p * 4 + 3] = 255;
  }
  return { width, height, data };
}

/** Horizontal gradient with a dark marker column (miniature fixture scene). */
function gradientWithMarker(width: number, height: number, markerShiftPx: number): RgbaImage {
  const data = new Uint8Array(width * height * 4);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const p = (y * width + x) * 4;
      const v = 70 + Math.round((140 * x) / (width - 1));
      const marker = x === 20 + markerShiftPx ? -55 : 0;
      const val = Math.max(0, Math.min(255, v + marker));
      data[p] = val;
      data[p + 1] = Math.max(0, Math.min(255, val - 20));
      data[p + 2] = Math.max(0, Math.min(255, val - 40));
      data[p + 3] = 255;
    }
  }
  return { width, height, data };
}

test("ssim: identical images score 1", () => {
  const a = gradientWithMarker(64, 64, 0);
  expect(ssimGrayscale(a, a)).toBe(1);
});

test("ssim: constant images score 1 (stabilizers handle zero variance)", () => {
  const a = solid(32, 32, [90, 120, 30]);
  const b = solid(32, 32, [90, 120, 30]);
  expect(ssimGrayscale(a, b)).toBe(1);
});

test("ssim: small graded noise stays near 1", () => {
  const a = gradientWithMarker(64, 64, 0);
  const b = { width: 64, height: 64, data: new Uint8Array(a.data) };
  for (let p = 0; p < 64 * 64; p++) {
    b.data[p * 4] = Math.max(0, b.data[p * 4] - 2);
    b.data[p * 4 + 1] = Math.max(0, b.data[p * 4 + 1] - 2);
    b.data[p * 4 + 2] = Math.max(0, b.data[p * 4 + 2] - 2);
  }
  expect(ssimGrayscale(a, b)).toBeGreaterThan(0.999);
});

test("ssim: a structural shift scores well below 1", () => {
  const a = gradientWithMarker(64, 64, 0);
  const shifted = gradientWithMarker(64, 64, 1);
  const score = ssimGrayscale(a, shifted);
  expect(score).toBeLessThan(0.995);
  // A one-column marker shift measures ~0.867 on this fixture.
  expect(score).toBeGreaterThan(0.8);
});

test("ssim: dimension mismatch throws", () => {
  const a = solid(32, 32, [0, 0, 0]);
  const b = solid(16, 16, [0, 0, 0]);
  expect(() => ssimGrayscale(a, b)).toThrow(/dimension mismatch/);
});

test("channelDelta: identical images score 0", () => {
  const a = gradientWithMarker(48, 48, 0);
  expect(channelDelta(a, a)).toEqual({ max: 0, mean: 0, hotPixels: 0, p999: 0 });
});

test("channelDelta: max/mean/hot reflect a localized edge shift", () => {
  const a = gradientWithMarker(64, 64, 0);
  const shifted = gradientWithMarker(64, 64, 2);
  const delta = channelDelta(a, shifted);
  // Marker is 55 levels below the gradient: the marker's old and new columns
  // both differ, so exactly two 64-pixel columns cross the hot threshold.
  expect(delta.max).toBe(55);
  expect(delta.hotPixels).toBe(128);
  // Localized shift: mean = max × (2 differing columns / 64 columns) = 1.71875.
  expect(delta.mean).toBeLessThan(2);
});
