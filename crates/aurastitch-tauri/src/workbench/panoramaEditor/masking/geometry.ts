import type { ExclusionRectV1 } from "../../../app/types";

export function buildRectFromPoints(
  start: { x: number; y: number },
  end: { x: number; y: number },
): ExclusionRectV1 {
  const x0 = Math.min(start.x, end.x);
  const y0 = Math.min(start.y, end.y);
  const x1 = Math.max(start.x, end.x);
  const y1 = Math.max(start.y, end.y);

  return {
    x: x0,
    y: y0,
    w: Math.max(1, x1 - x0 + 1),
    h: Math.max(1, y1 - y0 + 1),
  };
}

export function toImageCoord(options: {
  clientX: number;
  clientY: number;
  rectLeft: number;
  rectTop: number;
  rectWidth: number;
  rectHeight: number;
  imageWidth: number;
  imageHeight: number;
}) {
  const rx = (options.clientX - options.rectLeft) / options.rectWidth;
  const ry = (options.clientY - options.rectTop) / options.rectHeight;
  const width = Math.max(1, options.imageWidth);
  const height = Math.max(1, options.imageHeight);

  return {
    cx: Math.min(width - 1, Math.max(0, Math.round(rx * (width - 1)))),
    cy: Math.min(height - 1, Math.max(0, Math.round(ry * (height - 1)))),
  };
}
