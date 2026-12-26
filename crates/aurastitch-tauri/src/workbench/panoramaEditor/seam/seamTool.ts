/**
 * Seam-tool state machine (seam-editing E2). Pure functions — no React, no
 * IPC — so the tool semantics (guards, stroke accumulation, commit payload)
 * are unit-testable and the React/engine layers stay thin.
 *
 * The Seam tool paints per-image OWNERSHIP strokes
 * (hard label pins) on the output-canvas constraint raster. One pointer drag
 * is one stroke = one IPC commit = one undo entry (stroke-level coalescing;
 * the same batching has since been ported to the mask tool —
 * `mask_draw_brush_stroke` in masks.rs + `useMaskStrokeSession`).
 */

/** Why the Seam tool refuses to paint right now. */
export type SeamToolBlock =
  | { kind: "seam-off" }
  | { kind: "simple-mode" }
  | { kind: "no-images" }
  | { kind: "no-canvas" };

export type SeamToolGuardInput = {
  /** `project.photometric.seam` — seam finding is opt-in ("off" is shipped default). */
  seamSetting: string;
  /** `project.photometric.seam_mode` — constraints need the optimum (graphcut) finder. */
  seamMode: string;
  imageCount: number;
  /** Current base canvas (`editor.output_width/height`). */
  baseWidth: number;
  baseHeight: number;
};

export type SeamToolGuard = {
  paintingAllowed: boolean;
  /** Present exactly when painting is blocked; drives the actionable hint. */
  block: SeamToolBlock | null;
};

export function evaluateSeamToolGuard(input: SeamToolGuardInput): SeamToolGuard {
  if (input.imageCount === 0) {
    return { paintingAllowed: false, block: { kind: "no-images" } };
  }
  if (input.baseWidth <= 0 || input.baseHeight <= 0) {
    return { paintingAllowed: false, block: { kind: "no-canvas" } };
  }
  if (input.seamSetting !== "on") {
    return { paintingAllowed: false, block: { kind: "seam-off" } };
  }
  // The shipped default mode id for the optimum finder is "graphcut";
  // anything else (notably "simple") ignores constraints by contract.
  if (input.seamMode !== "graphcut") {
    return { paintingAllowed: false, block: { kind: "simple-mode" } };
  }
  return { paintingAllowed: true, block: null };
}

/** True when the authored raster predates the current base canvas (the
 * documented canvas-pinned v1 behavior: strokes rescale proportionally). */
export function constraintCanvasIsStale(
  constraints: { canvas_width: number; canvas_height: number } | null | undefined,
  baseWidth: number,
  baseHeight: number
): boolean {
  if (!constraints) return false;
  return constraints.canvas_width !== baseWidth || constraints.canvas_height !== baseHeight;
}

export type SeamDab = { x: number; y: number };

/** One committed stroke: one image's ownership (or an erase), one undo entry. */
export type SeamStroke = {
  imageId: number;
  erase: boolean;
  radius: number;
  dabs: SeamDab[];
};

export const SEAM_STROKE_MAX_DABS = 8192;
/** Drag samples closer than this (base px) to the previous dab are skipped. */
export const SEAM_STROKE_MIN_DAB_DISTANCE = 1;

export type SeamStrokeAccumulator = {
  /** Append a drag sample; returns false when the stroke is full (capped). */
  add: (x: number, y: number) => boolean;
  /** Snapshot the stroke so far (for the live overlay). */
  stroke: () => SeamStroke | null;
  dabs: () => SeamDab[];
  isFull: () => boolean;
};

export function createSeamStrokeAccumulator(props: {
  imageId: number;
  erase: boolean;
  radius: number;
  maxDabs?: number;
  minDistance?: number;
}): SeamStrokeAccumulator {
  const maxDabs = props.maxDabs ?? SEAM_STROKE_MAX_DABS;
  const minDistance = props.minDistance ?? SEAM_STROKE_MIN_DAB_DISTANCE;
  const dabs: SeamDab[] = [];
  return {
    add(x: number, y: number): boolean {
      if (dabs.length >= maxDabs) return false;
      if (!Number.isFinite(x) || !Number.isFinite(y)) return true;
      const last = dabs[dabs.length - 1];
      if (
        last &&
        Math.hypot(x - last.x, y - last.y) < minDistance
      ) {
        return true;
      }
      dabs.push({ x, y });
      return dabs.length < maxDabs;
    },
    stroke(): SeamStroke | null {
      if (dabs.length === 0) return null;
      return {
        imageId: props.imageId,
        erase: props.erase,
        radius: props.radius,
        dabs: [...dabs],
      };
    },
    dabs: () => [...dabs],
    isFull: () => dabs.length >= maxDabs,
  };
}

/** IPC args for `seam_constraint_apply_stroke` (snake_case contract). Dabs
 * are already base-canvas px from the engine; they pass through as f64 and
 * the backend rounds. */
export function seamStrokePayload(stroke: SeamStroke, baseWidth: number, baseHeight: number): {
  image_id: number;
  dabs: SeamDab[];
  radius: number;
  erase: boolean;
  canvas_width: number;
  canvas_height: number;
} {
  return {
    image_id: stroke.imageId,
    dabs: stroke.dabs,
    radius: stroke.radius,
    erase: stroke.erase,
    canvas_width: Math.max(0, Math.floor(baseWidth)),
    canvas_height: Math.max(0, Math.floor(baseHeight)),
  };
}
