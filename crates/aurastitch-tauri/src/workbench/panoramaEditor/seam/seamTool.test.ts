/**
 * Seam-tool state machine (seam-editing E2): guards, stroke accumulation,
 * commit payload. Pure unit tests — no DOM, no IPC.
 */

import { describe, expect, it } from "vite-plus/test";
import {
  constraintCanvasIsStale,
  createSeamStrokeAccumulator,
  evaluateSeamToolGuard,
  SEAM_STROKE_MAX_DABS,
  seamStrokePayload,
} from "./seamTool";

const ALLOWED = {
  seamSetting: "on",
  seamMode: "graphcut",
  imageCount: 3,
  baseWidth: 2048,
  baseHeight: 1024,
};

describe("evaluateSeamToolGuard", () => {
  it("allows painting when seam finding is on with the optimum finder", () => {
    const guard = evaluateSeamToolGuard(ALLOWED);
    expect(guard.paintingAllowed).toBe(true);
    expect(guard.block).toBeNull();
  });

  it("blocks with seam-off while photometric.seam is not on (shipped default)", () => {
    const guard = evaluateSeamToolGuard({ ...ALLOWED, seamSetting: "off" });
    expect(guard.paintingAllowed).toBe(false);
    expect(guard.block?.kind).toBe("seam-off");
  });

  it("blocks with simple-mode: the simple finder ignores constraints", () => {
    const guard = evaluateSeamToolGuard({ ...ALLOWED, seamMode: "simple" });
    expect(guard.paintingAllowed).toBe(false);
    expect(guard.block?.kind).toBe("simple-mode");
  });

  it("blocks without images or a canvas before the seam checks", () => {
    expect(evaluateSeamToolGuard({ ...ALLOWED, imageCount: 0 }).block?.kind).toBe("no-images");
    expect(evaluateSeamToolGuard({ ...ALLOWED, baseWidth: 0, baseHeight: 0 }).block?.kind).toBe(
      "no-canvas",
    );
  });
});

describe("constraintCanvasIsStale", () => {
  it("is false without constraints and when dims match", () => {
    expect(constraintCanvasIsStale(null, 2048, 1024)).toBe(false);
    expect(constraintCanvasIsStale({ canvas_width: 2048, canvas_height: 1024 }, 2048, 1024)).toBe(
      false,
    );
  });

  it("is true when either canvas dimension changed", () => {
    expect(constraintCanvasIsStale({ canvas_width: 1024, canvas_height: 1024 }, 2048, 1024)).toBe(
      true,
    );
    expect(constraintCanvasIsStale({ canvas_width: 2048, canvas_height: 512 }, 2048, 1024)).toBe(
      true,
    );
  });
});

describe("createSeamStrokeAccumulator", () => {
  it("collects the first dab and skips samples closer than the min distance", () => {
    const acc = createSeamStrokeAccumulator({ imageId: 1, erase: false, radius: 12 });
    expect(acc.add(10, 10)).toBe(true);
    expect(acc.add(10.5, 10.5)).toBe(true);
    expect(acc.dabs()).toEqual([{ x: 10, y: 10 }]);
    expect(acc.add(12, 11)).toBe(true);
    expect(acc.dabs()).toHaveLength(2);
  });

  it("caps the stroke at the max-dab budget (bounded memory)", () => {
    const acc = createSeamStrokeAccumulator({
      imageId: 0,
      erase: true,
      radius: 4,
      maxDabs: 5,
      minDistance: 0,
    });
    // add() returns "the accumulator can still accept more": the final dab
    // fills the budget, so it reports false after accepting.
    for (let i = 0; i < 4; i++) {
      expect(acc.add(i * 10, 0)).toBe(true);
    }
    expect(acc.add(40, 0)).toBe(false);
    expect(acc.isFull()).toBe(true);
    expect(acc.add(1000, 0)).toBe(false);
    expect(acc.dabs()).toHaveLength(5);
  });

  it("ignores non-finite samples without consuming the budget", () => {
    const acc = createSeamStrokeAccumulator({ imageId: 0, erase: false, radius: 1 });
    acc.add(Number.NaN, 5);
    acc.add(0, Number.POSITIVE_INFINITY);
    expect(acc.dabs()).toEqual([]);
  });

  it("stroke() snapshots (null while empty) and stays independent of later adds", () => {
    const acc = createSeamStrokeAccumulator({ imageId: 2, erase: true, radius: 7 });
    expect(acc.stroke()).toBeNull();
    acc.add(1, 2);
    acc.add(40, 2);
    const stroke = acc.stroke();
    expect(stroke).toEqual({
      imageId: 2,
      erase: true,
      radius: 7,
      dabs: [
        { x: 1, y: 2 },
        { x: 40, y: 2 },
      ],
    });
    acc.add(80, 2);
    expect(stroke?.dabs).toHaveLength(2);
  });
});

describe("seamStrokePayload", () => {
  it("builds the snake_case IPC args with the canvas the stroke was drawn on", () => {
    const acc = createSeamStrokeAccumulator({ imageId: 1, erase: false, radius: 24 });
    acc.add(10, 20);
    const payload = seamStrokePayload(acc.stroke()!, 2048, 1024);
    expect(payload).toEqual({
      image_id: 1,
      dabs: [{ x: 10, y: 20 }],
      radius: 24,
      erase: false,
      canvas_width: 2048,
      canvas_height: 1024,
    });
  });

  it("floors non-integer canvas dims (the backend budget check needs ints)", () => {
    const acc = createSeamStrokeAccumulator({ imageId: 0, erase: true, radius: 0 });
    acc.add(0, 0);
    const payload = seamStrokePayload(acc.stroke()!, 100.9, 50.5);
    expect(payload.canvas_width).toBe(100);
    expect(payload.canvas_height).toBe(50);
  });

  it("never produces a payload near the backend dab cap", () => {
    const acc = createSeamStrokeAccumulator({ imageId: 0, erase: false, radius: 1 });
    for (let i = 0; i < SEAM_STROKE_MAX_DABS * 2; i++) {
      acc.add(i, 0);
    }
    expect(acc.dabs().length).toBeLessThanOrEqual(SEAM_STROKE_MAX_DABS);
  });
});
