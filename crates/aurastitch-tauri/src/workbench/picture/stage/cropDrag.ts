/** Moving and resizing the crop, in base pixels. No rounding tricks: the
 * result is always whole pixels, inside the canvas and at least `MIN_CROP`. */

import type { Rect, Size } from "./viewport";

export type CropHandle = "move" | "t" | "r" | "b" | "l" | "tl" | "tr" | "bl" | "br";

/** Tab order: around the frame, clockwise from the left edge. */
export const CROP_HANDLES: ReadonlyArray<Exclude<CropHandle, "move">> = [
  "l",
  "tl",
  "t",
  "tr",
  "r",
  "br",
  "b",
  "bl",
];

export const MIN_CROP = 16;

const clamp = (value: number, low: number, high: number) =>
  Math.min(Math.max(value, low), Math.max(low, high));

/**
 * The crop after dragging `handle` by (dx, dy) from `start`. With an aspect
 * (width / height) the shape is kept: a corner keeps the opposite corner, an
 * edge keeps the opposite edge and the middle of the other direction.
 */
export function dragCrop(
  start: Rect,
  handle: CropHandle,
  dx: number,
  dy: number,
  base: Size,
  aspect: number | null = null,
): Rect {
  if (handle === "move") {
    return {
      x: Math.round(clamp(start.x + dx, 0, base.width - start.width)),
      y: Math.round(clamp(start.y + dy, 0, base.height - start.height)),
      width: start.width,
      height: start.height,
    };
  }
  let x0 = start.x;
  let y0 = start.y;
  let x1 = start.x + start.width;
  let y1 = start.y + start.height;
  const left = handle.includes("l");
  const right = handle.includes("r");
  const top = handle.includes("t");
  const bottom = handle.includes("b");
  if (left) x0 = clamp(x0 + dx, 0, x1 - MIN_CROP);
  if (right) x1 = clamp(x1 + dx, x0 + MIN_CROP, base.width);
  if (top) y0 = clamp(y0 + dy, 0, y1 - MIN_CROP);
  if (bottom) y1 = clamp(y1 + dy, y0 + MIN_CROP, base.height);
  if (aspect !== null && aspect > 0) {
    // The room is what the fixed edges leave; the wanted size is cut to it.
    const roomW = left
      ? x1
      : right
        ? base.width - x0
        : 2 * Math.min(mid(x0, x1), base.width - mid(x0, x1));
    const roomH = top
      ? y1
      : bottom
        ? base.height - y0
        : 2 * Math.min(mid(y0, y1), base.height - mid(y0, y1));
    const byWidth = left || right ? (top || bottom ? (x1 - x0) / aspect >= y1 - y0 : true) : false;
    let width = byWidth ? x1 - x0 : (y1 - y0) * aspect;
    width = Math.min(Math.max(width, MIN_CROP, MIN_CROP * aspect), roomW, roomH * aspect);
    const height = width / aspect;
    const cx = mid(x0, x1);
    const cy = mid(y0, y1);
    x0 = left ? x1 - width : right ? x0 : cx - width / 2;
    x1 = x0 + width;
    y0 = top ? y1 - height : bottom ? y0 : cy - height / 2;
    y1 = y0 + height;
  }
  return wholePixels(x0, y0, x1, y1, base);
}

/** The largest crop of the given shape inside `rect`, around its middle. */
export function shapeCrop(rect: Rect, aspect: number, base: Size): Rect {
  const width = Math.min(rect.width, rect.height * aspect);
  const height = width / aspect;
  const cx = rect.x + rect.width / 2;
  const cy = rect.y + rect.height / 2;
  return wholePixels(cx - width / 2, cy - height / 2, cx + width / 2, cy + height / 2, base);
}

function mid(a: number, b: number): number {
  return (a + b) / 2;
}

function wholePixels(x0: number, y0: number, x1: number, y1: number, base: Size): Rect {
  const x = Math.round(clamp(x0, 0, base.width - MIN_CROP));
  const y = Math.round(clamp(y0, 0, base.height - MIN_CROP));
  return {
    x,
    y,
    width: Math.min(base.width - x, Math.max(MIN_CROP, Math.round(x1 - x0))),
    height: Math.min(base.height - y, Math.max(MIN_CROP, Math.round(y1 - y0))),
  };
}
