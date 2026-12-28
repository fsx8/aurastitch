/**
 * View-local state: pan/zoom/roll that live ONLY in
 * the renderer — never project state, never undo. Panning the PE must not
 * modify the project.
 *
 * The view-local transform composes ahead of the global rotation in the ray
 * generator: `fit` places the base canvas on the stage, pan shifts the visible
 * uv window (a true re-projection in every projection — wrap-scroll falls out
 * of the uv wrap on wrapping projections), zoom scales it, roll/yaw/pitch
 * rotate the generated ray.
 */

import { rotationMatrixFromYawPitchRollDeg } from "../../math/euler";
import { WHOLE_BASE, type StageFit } from "../../picture/stage/viewport";
import type { Mat3 } from "../math/projections";

export class ViewModel {
  /** Where the base canvas lies at zoom 1 without pan. */
  fit: StageFit = WHOLE_BASE;
  /** View-local pan in base-uv units (+u = view content moves right). */
  panU = 0;
  panV = 0;
  /** View-local zoom factor; 1 = fit. >1 = zoomed in. */
  zoom = 1;
  /** View-local roll (degrees) — the canvas-edge/right-drag gesture. */
  rollDeg = 0;
  /** View-local yaw/pitch (degrees) — recentering (double-click). */
  yawDeg = 0;
  pitchDeg = 0;

  /** Back to the fitted view; the fit itself stays. */
  reset(): void {
    this.panU = 0;
    this.panV = 0;
    this.zoom = 1;
    this.rollDeg = 0;
    this.yawDeg = 0;
    this.pitchDeg = 0;
  }

  get isRotated(): boolean {
    return this.rollDeg !== 0 || this.yawDeg !== 0 || this.pitchDeg !== 0;
  }

  get isIdentity(): boolean {
    return this.panU === 0 && this.panV === 0 && this.zoom === 1 && !this.isRotated;
  }

  /** Size of the whole base canvas in stage uv, zoom included. */
  get scaleU(): number {
    return this.zoom * this.fit.scaleX;
  }
  get scaleV(): number {
    return this.zoom * this.fit.scaleY;
  }
  /** Base uv at the middle of the stage. */
  get centerU(): number {
    return this.fit.centerU + this.panU;
  }
  get centerV(): number {
    return this.fit.centerV + this.panV;
  }

  /** Stage uv → base uv, without view rotation. The shader does the same. */
  stageToBaseUv(u: number, v: number): [number, number] {
    return [(u - 0.5) / this.scaleU + this.centerU, (v - 0.5) / this.scaleV + this.centerV];
  }

  /** Base uv → stage uv, without view rotation, wrap or clipping. */
  baseToStageUv(u: number, v: number): [number, number] {
    return [(u - this.centerU) * this.scaleU + 0.5, (v - this.centerV) * this.scaleV + 0.5];
  }

  /** Moves `u` by whole canvas widths until it is on the stage, if it can be. */
  wrapStageU(u: number): number {
    const period = this.scaleU;
    return u - Math.floor(u / period) * period;
  }

  viewRotationMatrix(): Mat3 {
    // euler's RotationMatrix3 is structurally identical to Mat3.
    return rotationMatrixFromYawPitchRollDeg(this.yawDeg, this.pitchDeg, this.rollDeg);
  }

  /** Clamp pan so non-wrapping projections cannot scroll into empty space. */
  clampPan(wrapsU: boolean, maxV: number): void {
    if (!wrapsU || !this.fit.repeats) {
      this.panU = Math.min(0.5, Math.max(-0.5, this.panU));
    } else {
      // Keep the pan within one wrap so the number stays readable.
      if (this.panU > 1 || this.panU < -1) this.panU -= Math.trunc(this.panU);
    }
    this.panV = Math.min(maxV, Math.max(-maxV, this.panV));
  }
}
