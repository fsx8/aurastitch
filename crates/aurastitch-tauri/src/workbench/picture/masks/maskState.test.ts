import { describe, expect, it } from "vite-plus/test";
import { brushSizes, maskKey, paintOf } from "./maskState";
import { PhotoView } from "./photoView";

const sizes = brushSizes({ width: 6000, height: 4000 });

describe("the keys of Masks", () => {
  const brush = { tool: "brush", size: 200 } as const;
  it("chooses what to paint and with what", () => {
    expect(maskKey("r", brush, sizes)).toEqual({ paint: "hide", tool: "brush" });
    expect(maskKey("G", brush, sizes)).toEqual({ paint: "keep", tool: "brush" });
    expect(maskKey("e", { ...brush, tool: "fill" }, sizes)).toEqual({
      paint: "erase",
      tool: "fill",
    });
    expect(maskKey("f", brush, sizes)).toEqual({ tool: "fill" });
    expect(maskKey("f", { ...brush, tool: "fill" }, sizes)).toEqual({ tool: "brush" });
    expect(maskKey("d", { ...brush, tool: "points" }, sizes)).toEqual({ tool: "brush" });
    expect(maskKey("x", brush, sizes)).toBeNull();
  });

  it("changes the size of the brush within its limits", () => {
    expect(maskKey("l", brush, sizes)).toEqual({ size: 250 });
    expect(maskKey("k", brush, sizes)).toEqual({ size: 160 });
    expect(maskKey("l", { ...brush, size: sizes.largest }, sizes)).toEqual({ size: sizes.largest });
    expect(maskKey("k", { ...brush, size: null }, sizes)).toEqual({
      size: Math.round(sizes.usual * 0.8),
    });
  });
});

describe("paintOf", () => {
  it("hides in red, keeps in green and erases both", () => {
    expect(paintOf("hide", 1)).toEqual({ channels: [0], value: 255 });
    expect(paintOf("keep", 0.5)).toEqual({ channels: [1], value: 128 });
    expect(paintOf("erase", 0.5)).toEqual({ channels: [0, 1], value: 0 });
  });
});

describe("PhotoView", () => {
  function view() {
    const stage = document.createElement("div");
    Object.defineProperty(stage, "clientWidth", { value: 1068 });
    Object.defineProperty(stage, "clientHeight", { value: 668 });
    const photo = new PhotoView(() => {});
    photo.canvasElement = stage;
    photo.photo = { width: 5000, height: 2000 };
    photo.resetView();
    return photo;
  }

  it("fits the photo and puts it in the middle", () => {
    const photo = view();
    expect(photo.scale).toBeCloseTo(0.2);
    expect([photo.x, photo.y]).toEqual([34, 134]);
  });

  it("zooms at the pointer, and out to the whole photo at most", () => {
    const photo = view();
    const before = photo.pixelAt(700, 300);
    photo.zoomAt(700, 300, 4);
    const after = photo.pixelAt(700, 300);
    expect(after[0]).toBeCloseTo(before[0]);
    expect(after[1]).toBeCloseTo(before[1]);
    photo.zoomAt(100, 100, 0.01);
    expect(photo.scale).toBeCloseTo(0.2);
    expect([photo.x, photo.y]).toEqual([34, 134]);
  });

  it("does not lose the photo when it is moved", () => {
    const photo = view();
    photo.zoomAt(500, 300, 5);
    photo.panBy(-1e6, 1e6);
    expect(photo.x).toBe(34);
    expect(photo.y + photo.photo.height * photo.scale).toBeCloseTo(668 - 34);
  });
});
