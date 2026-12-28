import { describe, expect, it } from "vite-plus/test";
import { partOf, sizePart } from "./size";

describe("export size", () => {
  it("finds the full size again after half", () => {
    const full = { width: 9107, height: 3949 };
    expect(sizePart("a", full)).toEqual({ full, part: 1 });
    expect(sizePart("a", partOf(full, 0.5))).toEqual({ full, part: 0.5 });
    expect(sizePart("a", partOf(full, 0.25))).toEqual({ full, part: 0.25 });
  });

  it("takes another size as the new full size", () => {
    sizePart("b", { width: 4000, height: 2000 });
    const other = { width: 3000, height: 2000 };
    expect(sizePart("b", other)).toEqual({ full: other, part: 1 });
  });
});
