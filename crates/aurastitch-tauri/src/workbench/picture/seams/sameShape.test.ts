import { describe, expect, it } from "vitest";
import { sameShape } from "./SeamsColumn";

describe("sameShape", () => {
  const editor = { output_width: 5528, output_height: 9980 };

  it("knows the smaller raster of a large canvas", () => {
    expect(sameShape({ canvas_width: 2976, canvas_height: 5374 }, editor)).toBe(true);
  });

  it("sees another projection", () => {
    expect(sameShape({ canvas_width: 2976, canvas_height: 1500 }, editor)).toBe(false);
  });
});
