/**
 * Mask-paint stroke batching (per-stroke undo coalescing port). Pure
 * functions — no React, no IPC — so the tool semantics (drag accumulation,
 * guards, commit payload) are unit-testable and the React layer stays thin.
 *
 * One pointer drag is one stroke = one IPC commit to
 * `mask_draw_brush_stroke` = one undo entry (stroke-level coalescing,
 * mirroring the seam tool's `seam_constraint_apply_stroke` batching; masks
 * were per-dab before — documented UX change). The backend re-checks the dab
 * cap, so `MASK_STROKE_MAX_DABS` must stay in sync with the shared
 * backend-side `MAX_STROKE_DABS` (8192).
 */

/** A single stroke can never exceed the shared backend cap (8192 dabs). */
export const MASK_STROKE_MAX_DABS = 8192;
/** Drag samples closer than this (source-image px) to the previous dab are skipped. */
export const MASK_STROKE_MIN_DAB_DISTANCE = 1;

/**
 * Soft-brush alpha falloff at normalized radius `t` (0 = dab center,
 * 1 = rim) for `hardness` in [0, 1] (the panel's Hardness slider).
 *
 * Profile: full opacity out to the hardness plateau (`t <= h`),
 * then linear down to 0 at the rim. The extremes are the familiar anchors —
 * hardness 1 is the historical hard-edged disc (alpha 1 everywhere inside the
 * radius), hardness 0 is the fully linear center-to-rim fade — and every
 * intermediate hardness is monotone between them. The committed raster is
 * the backend's `draw_brush(..., hardness)`; this mirrors it for the local
 * stroke preview (and the browser-mock's mask raster) so what you see while
 * dragging matches what commits.
 */
export function softBrushAlpha(t: number, hardness: number): number {
  const h = Math.min(1, Math.max(0, hardness));
  if (t <= h) return 1; // inside the plateau (t < 0 clamps onto the center)
  if (h >= 1) return 0; // hard edge: strictly past the radius nothing paints
  return Math.min(1, Math.max(0, 1 - (t - h) / (1 - h)));
}

export type MaskStrokeDab = { x: number; y: number };

/** One committed stroke: one image, one brush configuration, one undo entry. */
export type MaskStroke = {
  imageId: number;
  radius: number;
  channel: number;
  value: number;
  hardness: number;
  dabs: MaskStrokeDab[];
};

export type MaskStrokeAccumulator = {
  /** Append a drag sample; returns false when the stroke is full (capped). */
  add: (x: number, y: number, onDab?: (x: number, y: number) => void) => boolean;
  /** Snapshot the stroke so far; null while nothing was accumulated. */
  stroke: () => MaskStroke | null;
  dabs: () => MaskStrokeDab[];
  isFull: () => boolean;
};

export function createMaskStrokeAccumulator(props: {
  imageId: number;
  radius: number;
  channel: number;
  value: number;
  hardness: number;
  maxDabs?: number;
  minDistance?: number;
}): MaskStrokeAccumulator {
  const maxDabs = props.maxDabs ?? MASK_STROKE_MAX_DABS;
  const minDistance = props.minDistance ?? MASK_STROKE_MIN_DAB_DISTANCE;
  const maxSpacing = Math.max(1, props.radius / 2);
  const dabs: MaskStrokeDab[] = [];
  return {
    add(x: number, y: number, onDab?: (x: number, y: number) => void): boolean {
      if (dabs.length >= maxDabs) return false;
      if (!Number.isFinite(x) || !Number.isFinite(y)) return true;
      const last = dabs[dabs.length - 1];
      const distance = last ? Math.hypot(x - last.x, y - last.y) : 0;
      if (last && distance < minDistance) return true;
      // Fast motion and coalesced pointer events can skip far more than a
      // brush diameter. Paint the segment using the same dabs on both paths.
      const steps = Math.max(1, Math.ceil(distance / maxSpacing));
      for (let i = 1; i <= steps && dabs.length < maxDabs; i += 1) {
        const px = last ? Math.round(last.x + ((x - last.x) * i) / steps) : x;
        const py = last ? Math.round(last.y + ((y - last.y) * i) / steps) : y;
        const previous = dabs[dabs.length - 1];
        if (previous?.x === px && previous.y === py) continue;
        dabs.push({ x: px, y: py });
        onDab?.(px, py);
      }
      return dabs.length < maxDabs;
    },
    stroke(): MaskStroke | null {
      if (dabs.length === 0) return null;
      return {
        imageId: props.imageId,
        radius: props.radius,
        channel: props.channel,
        value: props.value,
        hardness: props.hardness,
        dabs: [...dabs],
      };
    },
    dabs: () => [...dabs],
    isFull: () => dabs.length >= maxDabs,
  };
}

/** IPC args for `mask_draw_brush_stroke` (snake_case contract). Coordinates
 * are already source-image px from the mask geometry helpers. */
export function maskStrokePayload(stroke: MaskStroke): {
  image_id: number;
  dabs: MaskStrokeDab[];
  radius: number;
  channel: number;
  value: number;
  hardness: number;
} {
  return {
    image_id: stroke.imageId,
    dabs: stroke.dabs,
    radius: stroke.radius,
    channel: stroke.channel,
    value: stroke.value,
    hardness: stroke.hardness,
  };
}
