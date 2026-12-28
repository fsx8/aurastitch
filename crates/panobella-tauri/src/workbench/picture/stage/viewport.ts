/**
 * Where the panorama lies on the stage.
 *
 * Three coordinate systems meet here:
 * - base pixels: the whole output canvas of the project, up to 65,536 px wide.
 *   A pixel edge is a whole number, so a crop from x to x + width covers
 *   exactly that range;
 * - base uv: base pixels divided by the size of the base canvas;
 * - stage uv: CSS pixels of the stage divided by its size.
 *
 * A `StageFit` maps base uv to stage uv for the unzoomed view. The renderer,
 * the hit tests, the overlays and the engine frame all go through it, so they
 * cannot disagree about where a pixel is.
 */

export type Size = { width: number; height: number };
export type Rect = { x: number; y: number; width: number; height: number };
export type Insets = { top: number; right: number; bottom: number; left: number };

export type StageFit = {
  /** Width and height of the whole base canvas, in stage uv. */
  scaleX: number;
  scaleY: number;
  /** The base uv at the middle of the stage. */
  centerU: number;
  centerV: number;
  /** Show further copies of the canvas beside a projection that wraps. */
  repeats: boolean;
};

/** The whole base canvas on the whole element, whatever the proportions. */
export const WHOLE_BASE: Readonly<StageFit> = Object.freeze({
  scaleX: 1,
  scaleY: 1,
  centerU: 0.5,
  centerV: 0.5,
  repeats: true,
});

export function evenInsets(pixels: number): Insets {
  return { top: pixels, right: pixels, bottom: pixels, left: pixels };
}

/** Shows `shown` (base pixels) as large as possible inside the insets, in its
 * true proportions. */
export function fitRect(stage: Size, base: Size, shown: Rect, insets: Insets): StageFit {
  const stageW = Math.max(1, stage.width);
  const stageH = Math.max(1, stage.height);
  // A stage smaller than its insets still shows something.
  const roomW = Math.max(stageW * 0.2, stageW - insets.left - insets.right);
  const roomH = Math.max(stageH * 0.2, stageH - insets.top - insets.bottom);
  const perBasePixel = Math.min(
    roomW / Math.max(1, shown.width),
    roomH / Math.max(1, shown.height),
  );
  const scaleX = (base.width * perBasePixel) / stageW;
  const scaleY = (base.height * perBasePixel) / stageH;
  const middleX = (insets.left + (stageW - insets.right)) / 2 / stageW;
  const middleY = (insets.top + (stageH - insets.bottom)) / 2 / stageH;
  return {
    scaleX,
    scaleY,
    centerU: (shown.x + shown.width / 2) / base.width - (middleX - 0.5) / scaleX,
    centerV: (shown.y + shown.height / 2) / base.height - (middleY - 0.5) / scaleY,
    repeats: false,
  };
}

/** `rect` with `share` of its size added on every side, kept on the canvas. */
export function growRect(rect: Rect, share: number, base: Size): Rect {
  const x0 = Math.max(0, rect.x - rect.width * share);
  const y0 = Math.max(0, rect.y - rect.height * share);
  const x1 = Math.min(base.width, rect.x + rect.width * (1 + share));
  const y1 = Math.min(base.height, rect.y + rect.height * (1 + share));
  return { x: x0, y: y0, width: Math.max(1, x1 - x0), height: Math.max(1, y1 - y0) };
}

/**
 * What Frame shows: the crop and the picture around it, but never more than
 * `share` of the crop on a side. With automatic framing the canvas around the
 * picture can be many times larger than the picture.
 */
export function cropWithSurroundings(
  crop: Rect,
  content: Rect | null,
  base: Size,
  share = 0.5,
): Rect {
  const limit = growRect(crop, share, base);
  if (!content) return limit;
  const x0 = Math.max(limit.x, Math.min(crop.x, content.x));
  const y0 = Math.max(limit.y, Math.min(crop.y, content.y));
  const x1 = Math.min(
    limit.x + limit.width,
    Math.max(crop.x + crop.width, content.x + content.width),
  );
  const y1 = Math.min(
    limit.y + limit.height,
    Math.max(crop.y + crop.height, content.y + content.height),
  );
  return { x: x0, y: y0, width: Math.max(1, x1 - x0), height: Math.max(1, y1 - y0) };
}

/** The fit between two others, for the short move when the frame changes. */
export function mixFits(from: StageFit, to: StageFit, t: number): StageFit {
  // Scales move by ratio, or a large zoom step would rush at one end.
  const ratio = (a: number, b: number) => a * Math.pow(b / a, t);
  const scaleX = ratio(from.scaleX, to.scaleX);
  const scaleY = ratio(from.scaleY, to.scaleY);
  // The offset of the canvas moves evenly on the stage, not in the picture.
  const along = (cA: number, sA: number, cB: number, sB: number, s: number) =>
    ((cA - 0.5) * sA * (1 - t) + (cB - 0.5) * sB * t) / s + 0.5;
  return {
    scaleX,
    scaleY,
    centerU: along(from.centerU, from.scaleX, to.centerU, to.scaleX, scaleX),
    centerV: along(from.centerV, from.scaleY, to.centerV, to.scaleY, scaleY),
    repeats: to.repeats,
  };
}

export function sameFit(a: StageFit, b: StageFit): boolean {
  const near = (x: number, y: number) => Math.abs(x - y) < 1e-6;
  return (
    near(a.scaleX, b.scaleX) &&
    near(a.scaleY, b.scaleY) &&
    near(a.centerU, b.centerU) &&
    near(a.centerV, b.centerV) &&
    a.repeats === b.repeats
  );
}
