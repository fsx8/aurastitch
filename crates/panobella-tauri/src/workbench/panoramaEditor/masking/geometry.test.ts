import { describe, expect, it } from "vite-plus/test";
import { buildRectFromPoints, toImageCoord } from "./geometry";

describe("mask geometry", () => {
  it("builds inclusive rectangles from two drag points", () => {
    expect(buildRectFromPoints({ x: 8, y: 10 }, { x: 2, y: 4 })).toEqual({
      x: 2,
      y: 4,
      w: 7,
      h: 7,
    });
  });

  it("maps viewport coordinates into clamped image coordinates", () => {
    expect(
      toImageCoord({
        clientX: 150,
        clientY: 80,
        rectLeft: 50,
        rectTop: 20,
        rectWidth: 200,
        rectHeight: 100,
        imageWidth: 4000,
        imageHeight: 2000,
      }),
    ).toEqual({
      cx: 2000,
      cy: 1199,
    });
  });
});
