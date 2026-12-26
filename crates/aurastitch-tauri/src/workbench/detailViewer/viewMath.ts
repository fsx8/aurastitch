/**
 * Detail Viewer virtual-camera math.
 *
 * Reuses the PE renderer's projection math (`workbench/renderer/math`, the exact
 * TS port of the engine's `render/warp.rs` + `euler.rs`) to sample an
 * already-rendered equirectangular preview as a rectilinear (perspective)
 * view looking at (yaw, pitch) with a diagonal field of view:
 *
 * 1. out-pixel → view-space direction: `worldDirForBaseOutput("rectilinear")`
 *    with the horizontal FoV derived from the diagonal FoV + canvas aspect;
 * 2. view → world: the engine's global-rotation application
 *    (`applyGlobalRotation`, transpose) with the Euler matrix for
 *    (yaw, pitch, 0) — the same camera convention the pipeline's perspective
 *    detail-view mode uses when it aims at a world direction;
 * 3. world direction → equirect UV: the spherical branch of the picking
 *    inverse (`bearingFromPixelForProjection`).
 *
 * The chain reproduces the engine's rectilinear view of a stitched spherical
 * panorama, but it runs frontend-only over the preview frame, so it is
 * preview-grade sampling, not a re-stitch. All functions are pure and
 * canvas-free (typed arrays in/out) so they stay unit-testable in jsdom.
 */

import {
  applyGlobalRotation,
  bearingFromPixelForProjection,
  DEFAULT_PROJECTION_SETTINGS,
  worldDirForBaseOutput,
  type Mat3,
  type ProjectionSettings,
} from "../renderer/math/projections";
import { rotationMatrixFromYawPitchRollDeg } from "../math/euler";

/** The virtual camera: yaw/pitch in degrees, diagonal FoV. */
export type DvViewState = {
  yawDeg: number;
  pitchDeg: number;
  fovDeg: number;
};

/** Detail Viewer defaults: 0° / 0° / 50° (diagonal). */
export const DV_DEFAULT_FOV_DEG = 50;
export const DV_DEFAULT_VIEW: DvViewState = {
  yawDeg: 0,
  pitchDeg: 0,
  fovDeg: DV_DEFAULT_FOV_DEG,
};

export const DV_YAW_MIN = -180;
export const DV_YAW_MAX = 180;
export const DV_PITCH_MIN = -90;
export const DV_PITCH_MAX = 90;
export const DV_FOV_MIN = 1;
export const DV_FOV_MAX = 150;

/** Wrap a yaw to `(−180, 180]` so nudging past the seam stays continuous. */
export function wrapYawDeg(value: number): number {
  if (!Number.isFinite(value)) return 0;
  const wrapped = ((value % 360) + 540) % 360 - 180;
  return wrapped === -180 ? 180 : wrapped;
}

export function clampPitchDeg(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.min(DV_PITCH_MAX, Math.max(DV_PITCH_MIN, value));
}

export function clampFovDeg(value: number): number {
  if (!Number.isFinite(value)) return DV_DEFAULT_FOV_DEG;
  return Math.min(DV_FOV_MAX, Math.max(DV_FOV_MIN, value));
}

/**
 * Clamp a full view state into the per-axis ranges (input commits).
 */
export function normalizeDvView(view: DvViewState): DvViewState {
  return {
    yawDeg: wrapYawDeg(view.yawDeg),
    pitchDeg: clampPitchDeg(view.pitchDeg),
    fovDeg: clampFovDeg(view.fovDeg),
  };
}

/**
 * Horizontal FoV implied by a diagonal FoV over a `width × height` canvas:
 * `tan(hfov/2) = tan(fov/2) · w/√(w²+h²)` (and the matching vertical half),
 * which keeps `√(tanHalfH² + tanHalfV²) = tan(fov/2)` exactly — the diagonal
 * of the rectilinear frustum.
 */
export function horizontalFovFromDiagonalDeg(
  fovDeg: number,
  width: number,
  height: number
): number {
  const w = Math.max(1, width);
  const h = Math.max(1, height);
  const tanHalfDiag = Math.tan(((fovDeg * Math.PI) / 180) * 0.5);
  const tanHalfH = (tanHalfDiag * w) / Math.sqrt(w * w + h * h);
  return 2 * Math.atan(tanHalfH) * (180 / Math.PI);
}

/**
 * Equirectangular UV that the Detail Viewer pixel `(x, y)` shows when the
 * virtual camera looks at `view`. `(u, v)` is normalized over the source
 * preview (`srcW × srcH`); `null` only when the spherical inverse cannot
 * produce a bearing (degenerate direction), which never happens for
 * well-formed inputs.
 */
export function equirectUvForViewPixel(
  view: DvViewState,
  outW: number,
  outH: number,
  x: number,
  y: number,
  srcW: number,
  srcH: number,
  settings: ProjectionSettings = DEFAULT_PROJECTION_SETTINGS
): [number, number] | null {
  const rotation = rotationMatrixFromYawPitchRollDeg(view.yawDeg, view.pitchDeg, 0);
  const hfovDeg = horizontalFovFromDiagonalDeg(view.fovDeg, outW, outH);
  const viewDir = worldDirForBaseOutput(
    "rectilinear",
    settings,
    outW,
    outH,
    x,
    y,
    hfovDeg,
    0,
    0
  );
  const worldDir = applyGlobalRotation(rotation, viewDir);
  const pixel = bearingFromPixelForProjection(
    "spherical",
    settings,
    srcW,
    srcH,
    worldDir,
    0,
    0,
    0
  );
  if (!pixel) return null;
  const denomW = Math.max(2, srcW) - 1;
  const denomH = Math.max(2, srcH) - 1;
  return [pixel[0] / denomW, pixel[1] / denomH];
}

/** Bilinear RGBA8 sample at normalized `(u, v)` (edge-clamped). */
function sampleBilinear(
  source: Uint8ClampedArray,
  sw: number,
  sh: number,
  u: number,
  v: number,
  out: [number, number, number, number]
): void {
  const x = Math.min(sw - 1, Math.max(0, u * (sw - 1)));
  const y = Math.min(sh - 1, Math.max(0, v * (sh - 1)));
  const x0 = Math.min(sw - 1, Math.max(0, Math.floor(x)));
  const y0 = Math.min(sh - 1, Math.max(0, Math.floor(y)));
  const x1 = Math.min(sw - 1, x0 + 1);
  const y1 = Math.min(sh - 1, y0 + 1);
  const fx = x - x0;
  const fy = y - y0;
  const o00 = (y0 * sw + x0) * 4;
  const o01 = (y0 * sw + x1) * 4;
  const o10 = (y1 * sw + x0) * 4;
  const o11 = (y1 * sw + x1) * 4;
  for (let c = 0; c < 4; c++) {
    const top = source[o00 + c] * (1 - fx) + source[o01 + c] * fx;
    const bottom = source[o10 + c] * (1 - fx) + source[o11 + c] * fx;
    out[c] = top * (1 - fy) + bottom * fy;
  }
}

/** Opaque dark fallback for degenerate directions (matches the canvas bg). */
const FallbackPixel: [number, number, number, number] = [47, 47, 47, 255];

/**
 * Render the virtual camera into `target` (RGBA8, `tw × th`), sampling the
 * equirectangular `source` (`sw × sh`) rectilinearly at `(yaw, pitch)` with
 * the diagonal FoV. Deterministic; `source` may be null while the preview
 * frame is still loading (the target then keeps the fallback fill).
 */
export function renderRectilinearView(
  target: Uint8ClampedArray,
  tw: number,
  th: number,
  source: Uint8ClampedArray | null,
  sw: number,
  sh: number,
  view: DvViewState,
  settings: ProjectionSettings = DEFAULT_PROJECTION_SETTINGS
): void {
  const rotation: Mat3 = rotationMatrixFromYawPitchRollDeg(
    view.yawDeg,
    view.pitchDeg,
    0
  );
  const hfovDeg = horizontalFovFromDiagonalDeg(view.fovDeg, tw, th);
  const denomW = Math.max(2, sw) - 1;
  const denomH = Math.max(2, sh) - 1;
  const pixel: [number, number, number, number] = [0, 0, 0, 0];

  for (let ty = 0; ty < th; ty++) {
    for (let tx = 0; tx < tw; tx++) {
      const viewDir = worldDirForBaseOutput(
        "rectilinear",
        settings,
        tw,
        th,
        tx,
        ty,
        hfovDeg,
        0,
        0
      );
      const worldDir = applyGlobalRotation(rotation, viewDir);
      const uv = bearingFromPixelForProjection(
        "spherical",
        settings,
        sw,
        sh,
        worldDir,
        0,
        0,
        0
      );
      const o = (ty * tw + tx) * 4;
      if (uv && source) {
        sampleBilinear(source, sw, sh, uv[0] / denomW, uv[1] / denomH, pixel);
      } else {
        pixel[0] = FallbackPixel[0];
        pixel[1] = FallbackPixel[1];
        pixel[2] = FallbackPixel[2];
        pixel[3] = FallbackPixel[3];
      }
      target[o] = pixel[0];
      target[o + 1] = pixel[1];
      target[o + 2] = pixel[2];
      target[o + 3] = pixel[3];
    }
  }
}
