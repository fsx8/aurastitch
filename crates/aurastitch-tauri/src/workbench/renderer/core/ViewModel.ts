/**
 * View-local state: pan/zoom/roll that live ONLY in
 * the renderer — never project state, never undo. Panning the PE must not
 * modify the project.
 *
 * The view-local transform composes ahead of the global rotation in the ray
 * generator: pan shifts the visible uv window (a true re-projection in every
 * projection — wrap-scroll falls out of the uv wrap on wrapping projections),
 * zoom scales it, roll/yaw/pitch rotate the generated ray.
 */

import { rotationMatrixFromYawPitchRollDeg } from "../../math/euler";
import type { Mat3 } from "../math/projections";

export class ViewModel {
  /** View-local pan in base-uv units (+u = view content moves right). */
  panU = 0;
  panV = 0;
  /** View-local zoom factor; 1 = fit (whole base view). >1 = zoomed in. */
  zoom = 1;
  /** View-local roll (degrees) — the canvas-edge/right-drag gesture. */
  rollDeg = 0;
  /** View-local yaw/pitch (degrees) — recentering (double-click). */
  yawDeg = 0;
  pitchDeg = 0;

  reset(): void {
    this.panU = 0;
    this.panV = 0;
    this.zoom = 1;
    this.rollDeg = 0;
    this.yawDeg = 0;
    this.pitchDeg = 0;
  }

  get isIdentity(): boolean {
    return (
      this.panU === 0 &&
      this.panV === 0 &&
      this.zoom === 1 &&
      this.rollDeg === 0 &&
      this.yawDeg === 0 &&
      this.pitchDeg === 0
    );
  }

  viewRotationMatrix(): Mat3 {
    // euler's RotationMatrix3 is structurally identical to Mat3.
    return rotationMatrixFromYawPitchRollDeg(this.yawDeg, this.pitchDeg, this.rollDeg);
  }

  /** Clamp pan so non-wrapping projections cannot scroll into empty space. */
  clampPan(wrapsU: boolean, maxV: number): void {
    if (!wrapsU) {
      this.panU = Math.min(0.5, Math.max(-0.5, this.panU));
    } else {
      // Keep the pan within one wrap so the number stays readable.
      if (this.panU > 1 || this.panU < -1) this.panU -= Math.trunc(this.panU);
    }
    this.panV = Math.min(maxV, Math.max(-maxV, this.panV));
  }
}
