/**
 * Mask stroke batching unit tests (per-stroke undo coalescing port): pure
 * functions — no DOM, no IPC. Mirrors seamTool.test.ts.
 */

import { describe, expect, it } from "vite-plus/test";
import {
  createMaskStrokeAccumulator,
  MASK_STROKE_MAX_DABS,
  MASK_STROKE_MIN_DAB_DISTANCE,
  maskStrokePayload,
  softBrushAlpha,
} from "./maskStrokeTool";

function makeAccumulator(
  overrides: Partial<Parameters<typeof createMaskStrokeAccumulator>[0]> = {},
) {
  return createMaskStrokeAccumulator({
    imageId: 3,
    radius: 12,
    channel: 0,
    value: 255,
    hardness: 0.5,
    ...overrides,
  });
}

describe("createMaskStrokeAccumulator", () => {
  it("accumulates drag samples into one stroke snapshot", () => {
    const acc = makeAccumulator();
    expect(acc.stroke()).toBeNull();
    acc.add(1, 2);
    acc.add(4, 2);
    acc.add(7, 5);
    const stroke = acc.stroke();
    expect(stroke).not.toBeNull();
    expect(stroke!.imageId).toBe(3);
    expect(stroke!.radius).toBe(12);
    expect(stroke!.channel).toBe(0);
    expect(stroke!.value).toBe(255);
    expect(stroke!.hardness).toBe(0.5);
    expect(stroke!.dabs).toEqual([
      { x: 1, y: 2 },
      { x: 4, y: 2 },
      { x: 7, y: 5 },
    ]);
  });

  it("skips samples closer than the minimum distance to the previous dab", () => {
    const acc = makeAccumulator();
    acc.add(10, 10);
    // Sub-pixel jitter: skipped, but the stroke stays open.
    expect(acc.add(10.5, 10.5)).toBe(true);
    expect(acc.dabs()).toEqual([{ x: 10, y: 10 }]);
    // A real move past the threshold lands.
    expect(acc.add(12, 10)).toBe(true);
    expect(acc.dabs()).toHaveLength(2);
  });

  it("drops non-finite coordinates without filling the cap", () => {
    const acc = makeAccumulator();
    expect(acc.add(Number.NaN, 1)).toBe(true);
    expect(acc.add(1, Number.POSITIVE_INFINITY)).toBe(true);
    expect(acc.dabs()).toEqual([]);
    expect(acc.add(3, 4)).toBe(true);
    expect(acc.dabs()).toEqual([{ x: 3, y: 4 }]);
  });

  it("caps the stroke at maxDabs and reports fullness", () => {
    const acc = makeAccumulator({ maxDabs: 3, minDistance: 0 });
    expect(acc.add(0, 0)).toBe(true);
    expect(acc.add(1, 0)).toBe(true);
    expect(acc.add(2, 0)).toBe(false);
    expect(acc.isFull()).toBe(true);
    expect(acc.add(3, 0)).toBe(false);
    expect(acc.dabs()).toHaveLength(3);
    expect(acc.stroke()!.dabs).toHaveLength(3);
  });

  it("shares the backend 8192-dab cap", () => {
    // The backend re-checks `MAX_STROKE_DABS` (8192); a frontend cap above it
    // would get strokes rejected at commit time.
    expect(MASK_STROKE_MAX_DABS).toBe(8192);
    expect(MASK_STROKE_MIN_DAB_DISTANCE).toBe(1);
  });
});

describe("maskStrokePayload", () => {
  it("builds the snake_case `mask_draw_brush_stroke` IPC args", () => {
    const acc = makeAccumulator({ imageId: 7, channel: 1, value: 128 });
    acc.add(5, 6);
    acc.add(9, 6);
    const payload = maskStrokePayload(acc.stroke()!);
    expect(payload).toEqual({
      image_id: 7,
      dabs: [
        { x: 5, y: 6 },
        { x: 9, y: 6 },
      ],
      radius: 12,
      channel: 1,
      value: 128,
      hardness: 0.5,
    });
  });
});

describe("softBrushAlpha", () => {
  it("hardness 1 is the historical hard-edged disc", () => {
    expect(softBrushAlpha(0, 1)).toBe(1);
    expect(softBrushAlpha(0.5, 1)).toBe(1);
    expect(softBrushAlpha(0.999, 1)).toBe(1);
    expect(softBrushAlpha(1, 1)).toBe(1); // closed plateau: the whole disc paints
    expect(softBrushAlpha(1.0001, 1)).toBe(0);
  });

  it("hardness 0 is the fully linear center-to-rim fade", () => {
    expect(softBrushAlpha(0, 0)).toBe(1);
    expect(softBrushAlpha(0.25, 0)).toBeCloseTo(0.75);
    expect(softBrushAlpha(0.5, 0)).toBeCloseTo(0.5);
    expect(softBrushAlpha(1, 0)).toBe(0);
  });

  it("mid hardness plateaus at the hardness fraction then fades linearly", () => {
    expect(softBrushAlpha(0.5, 0.5)).toBe(1);
    expect(softBrushAlpha(0.75, 0.5)).toBeCloseTo(0.5);
    expect(softBrushAlpha(1, 0.5)).toBe(0);
  });

  it("is monotone in hardness between the extremes for every radius", () => {
    for (const t of [0.1, 0.3, 0.5, 0.7, 0.9]) {
      for (let h = 0; h <= 10; h += 1) {
        const hardness = h / 10;
        // Harder brush => more coverage: bounded by the fully soft (h=0)
        // profile below and the hard disc (h=1) above, nondecreasing in h.
        expect(softBrushAlpha(t, hardness)).toBeGreaterThanOrEqual(softBrushAlpha(t, 0) - 1e-12);
        expect(softBrushAlpha(t, hardness)).toBeLessThanOrEqual(softBrushAlpha(t, 1) + 1e-12);
        if (hardness < 1) {
          expect(softBrushAlpha(t, hardness)).toBeLessThanOrEqual(
            softBrushAlpha(t, hardness + 0.1) + 1e-12,
          );
        }
      }
    }
  });

  it("clamps out-of-range inputs instead of producing non-finite alphas", () => {
    expect(softBrushAlpha(-0.5, 0.5)).toBe(1);
    expect(softBrushAlpha(1.5, 0.5)).toBe(0);
    expect(softBrushAlpha(0.5, -0.2)).toBe(softBrushAlpha(0.5, 0));
    expect(softBrushAlpha(0.5, 1.2)).toBe(softBrushAlpha(0.5, 1));
  });
});
