import { describe, expect, it } from "vite-plus/test";
import { CROP_HANDLES, dragCrop, MIN_CROP, shapeCrop } from "./cropDrag";

const base = { width: 4000, height: 2000 };
const start = { x: 1000, y: 500, width: 1200, height: 600 };

describe("dragCrop", () => {
  it("moves without changing the size and stops at the canvas", () => {
    expect(dragCrop(start, "move", 100, -50, base)).toEqual({ ...start, x: 1100, y: 450 });
    expect(dragCrop(start, "move", 9999, 9999, base)).toEqual({ ...start, x: 2800, y: 1400 });
    expect(dragCrop(start, "move", -9999, -9999, base)).toEqual({ ...start, x: 0, y: 0 });
  });

  it("moves only the grabbed edges", () => {
    expect(dragCrop(start, "l", 100, 40, base)).toEqual({ ...start, x: 1100, width: 1100 });
    expect(dragCrop(start, "br", 50, 40, base)).toEqual({ ...start, width: 1250, height: 640 });
    expect(dragCrop(start, "t", 50, -40, base)).toEqual({ ...start, y: 460, height: 640 });
  });

  it("never gets smaller than the minimum or larger than the canvas", () => {
    for (const handle of CROP_HANDLES) {
      for (const [dx, dy] of [
        [9999, 9999],
        [-9999, -9999],
        [9999, -9999],
      ]) {
        for (const aspect of [null, 2, 0.5, 3]) {
          const crop = dragCrop(start, handle, dx, dy, base, aspect);
          expect(crop.width).toBeGreaterThanOrEqual(MIN_CROP);
          expect(crop.height).toBeGreaterThanOrEqual(MIN_CROP);
          expect(crop.x).toBeGreaterThanOrEqual(0);
          expect(crop.y).toBeGreaterThanOrEqual(0);
          expect(crop.x + crop.width).toBeLessThanOrEqual(base.width);
          expect(crop.y + crop.height).toBeLessThanOrEqual(base.height);
        }
      }
    }
  });

  it("keeps the shape and the opposite corner", () => {
    const crop = dragCrop(start, "br", 200, 10, base, 2);
    expect(crop).toEqual({ x: 1000, y: 500, width: 1400, height: 700 });
    const edge = dragCrop(start, "r", 200, 0, base, 2);
    expect(edge.width / edge.height).toBeCloseTo(2, 2);
    expect(edge.y + edge.height / 2).toBe(start.y + start.height / 2);
  });
});

describe("shapeCrop", () => {
  it("takes the largest crop of the shape around the middle", () => {
    expect(shapeCrop(start, 1, base)).toEqual({ x: 1300, y: 500, width: 600, height: 600 });
    expect(shapeCrop(start, 3, base)).toEqual({ x: 1000, y: 600, width: 1200, height: 400 });
  });
});
