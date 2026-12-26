/**
 * TS port of the engine's lens math.
 *
 * 1:1 port of `crates/aurastitch-core/src/lens/model.rs`: OpenCV radtan
 * (k1/k2/k3 + p1/p2) distort + `project_bearing_to_pixel_radtan` with the
 * radtan valid-domain fold guard (the render direction) + the
 * residual-checked damped-Newton `undistort_radtan` (CP-marker pixel→ray
 * only, hundreds of points; `null` when no invertible preimage exists) +
 * the plain pinhole fallback, plus the ADR-0022 equidistant-fisheye model
 * dispatch (`kind: "FisheyeEquidistant"`): same radius normalization, same
 * polynomial composed on the angle-domain radius, same image-circle culls.
 * Op order mirrors the Rust implementation (documented op order, design doc
 * §9); the legacy pinhole/radtan branch with k = p = 0 is arithmetically
 * unchanged by the guard (every factor is 1 and the frame disk inscribes
 * the pixel rectangle).
 */

import type { Vec3 } from "./projections";

/** `lens::model::LensModelKind` (wire: the Rust variant names). */
export type LensModelKindWire = "PinholeRadtan" | "FisheyeEquidistant";

/** `lens::model::FisheyeCircleParams` (wire: the Rust variant names). */
export type FisheyeCircleParamsWire = {
  format: "Circular" | "Fullframe";
  fov_deg: number;
};

/** `lens::model::LensParams`. `kind`/`fisheye` are the ADR-0022 input lens
 * model; legacy project JSON omits both (serde-skipped at default), which
 * selects the legacy pinhole+radtan behavior — keep them optional so every
 * pre-existing construction site stays valid. */
export type LensParams = {
  fx: number;
  fy: number;
  cx: number;
  cy: number;
  k1: number;
  k2: number;
  k3: number;
  p1: number;
  p2: number;
  kind?: LensModelKindWire | null;
  fisheye?: FisheyeCircleParamsWire | null;
};

/** True when the params select the equidistant-fisheye input model
 * (ADR-0022). Anything else — including the missing `kind` on legacy
 * projects — is the legacy pinhole+radtan path, so the dispatch can never
 * change existing projects' behavior. */
export function isFisheyeEquidistant(p: LensParams): boolean {
  return p.kind === "FisheyeEquidistant";
}

/** `FisheyeCircleParams::theta_max_rad`: half the published FoV (the maximum
 * angle from the optical axis that lands inside the image circle), with the
 * Rust's clamp(1, 359) guard, in radians (same `(fov/2)·(π/180)`
 * association as the Rust `to_radians`). */
export function fisheyeThetaMaxRad(p: LensParams): number {
  const fovDeg = p.fisheye?.fov_deg ?? 180;
  const clamped = Math.min(359, Math.max(1, fovDeg));
  return (clamped * 0.5) * (Math.PI / 180);
}

/** Per-image camera (subset of `CameraPose` the renderer consumes). */
export type CameraIntrinsics =
  | { kind: "lens"; lens: LensParams }
  | { kind: "pinhole"; focalLengthPx: number };

/** `distort_radtan`. */
export function distortRadtan(p: LensParams, x: number, y: number): [number, number] {
  const r2 = x * x + y * y;
  const r4 = r2 * r2;
  const r6 = r4 * r2;
  const radial = 1 + p.k1 * r2 + p.k2 * r4 + p.k3 * r6;
  const xTan = 2 * p.p1 * x * y + p.p2 * (r2 + 2 * x * x);
  const yTan = p.p1 * (r2 + 2 * y * y) + 2 * p.p2 * x * y;
  return [x * radial + xTan, y * radial + yTan];
}

/**
 * Radtan valid-domain guard — the mirror of the CPU contract in
 * `lens::model` (`radtan_undistorted_point_in_domain`) and the GPU/GL
 * kernels: with t = r² the UNDISTORTED planar radius squared and
 * D(t) = 1 + k1·t + k2·t² + k3·t³, the radial map must stay locally
 * invertible and orientation-preserving — D > 0 (no origin flip) and
 * d(r·D)/dr = 1 + 3k1·t + 5k2·t² + 7k3·t³ > 0 (strict monotonicity; past
 * its root far off-axis bearings fold back inside the frame, e.g. ≈46.6°
 * for k1 = −0.3) — and the full radial+tangential Jacobian must stay
 * positive definite (det > 0, J11 > 0, J22 > 0: a symmetric P-matrix is
 * globally injective on the convex disk, so a purely tangential fold cannot
 * hide behind a radius bound).
 */
export function radtanUndistortedPointInDomain(p: LensParams, x: number, y: number): boolean {
  const r2 = x * x + y * y;
  const r4 = r2 * r2;
  const d = 1 + p.k1 * r2 + p.k2 * r4 + p.k3 * r4 * r2;
  const dmono = 1 + 3 * p.k1 * r2 + 5 * p.k2 * r4 + 7 * p.k3 * r4 * r2;
  if (!(d > 1e-12 && dmono > 1e-12)) return false;
  const dprime = p.k1 + 2 * p.k2 * r2 + 3 * p.k3 * r4;
  const j11 = d + 2 * x * x * dprime + 2 * p.p1 * y + 6 * p.p2 * x;
  const j12 = 2 * x * y * dprime + 2 * p.p1 * x + 2 * p.p2 * y;
  const j22 = d + 2 * y * y * dprime + 6 * p.p1 * y + 2 * p.p2 * x;
  const det = j11 * j22 - j12 * j12;
  return det > 1e-12 && j11 > 0 && j22 > 0;
}

/**
 * Distorted-side practical frame bound: the distorted landing must
 * stay inside the principal-point-centered corner disk
 * `(cx/fx)² + (cy/fy)²` times `(1 + 0.02)²`. The pixel rectangle inscribes
 * that disk, so legitimate calibrated FOV is never rejected. Fisheye paths
 * do not apply it — the image circle (θ ≤ fov/2) is their coverage
 * contract.
 */
export function radtanDistortedInPracticalFrame(
  p: LensParams,
  xd: number,
  yd: number
): boolean {
  const limit = ((p.cx / p.fx) ** 2 + (p.cy / p.fy) ** 2) * 1.02 * 1.02;
  return xd * xd + yd * yd <= limit;
}

/**
 * `undistort_radtan` — damped Newton iteration on the analytic symmetric
 * Jacobian with a residual-checked convergence contract (the mirror of the
 * Rust implementation): returns `null` when the iteration fails
 * (non-finite iterates, singular Jacobian — e.g. a pixel in a radtan fold
 * with no invertible preimage — or a residual that cannot be reduced).
 * With k = p = 0 the first residual is zero and the input is returned
 * unchanged, matching the legacy fixed-point loop bit-for-bit.
 */
export function undistortRadtan(p: LensParams, xd: number, yd: number): [number, number] | null {
  if (!Number.isFinite(xd) || !Number.isFinite(yd)) return null;
  const TOL = 1e-12;
  const MAX_ITERS = 25;
  const DAMPING_STEPS = 6;
  let x = xd;
  let y = yd;
  for (let i = 0; i < MAX_ITERS; i++) {
    const [xEst, yEst] = distortRadtan(p, x, y);
    const ex = xEst - xd;
    const ey = yEst - yd;
    const r2 = ex * ex + ey * ey;
    if (!Number.isFinite(r2) || !Number.isFinite(x) || !Number.isFinite(y)) return null;
    if (r2 <= TOL * TOL) return [x, y];
    const r2j = x * x + y * y;
    const dprime = p.k1 + 2 * p.k2 * r2j + 3 * p.k3 * r2j * r2j;
    const d = 1 + p.k1 * r2j + p.k2 * r2j * r2j + p.k3 * r2j * r2j * r2j;
    const j11 = d + 2 * x * x * dprime + 2 * p.p1 * y + 6 * p.p2 * x;
    const j12 = 2 * x * y * dprime + 2 * p.p1 * x + 2 * p.p2 * y;
    const j22 = d + 2 * y * y * dprime + 6 * p.p1 * y + 2 * p.p2 * x;
    const det = j11 * j22 - j12 * j12;
    // Singular Jacobian: the point sits on (or past) a fold of the forward
    // map — no usable Newton step exists.
    if (!Number.isFinite(det) || Math.abs(det) <= 1e-12) return null;
    const dx = (j22 * ex - j12 * ey) / det;
    const dy = (-j12 * ex + j11 * ey) / det;
    let accepted = false;
    let lambda = 1;
    for (let s = 0; s < DAMPING_STEPS; s++) {
      const xn = x - lambda * dx;
      const yn = y - lambda * dy;
      const [xnEst, ynEst] = distortRadtan(p, xn, yn);
      const rn2 = (xnEst - xd) ** 2 + (ynEst - yd) ** 2;
      if (Number.isFinite(rn2) && rn2 < r2) {
        x = xn;
        y = yn;
        accepted = true;
        break;
      }
      lambda *= 0.5;
    }
    if (!accepted) return null;
  }
  return null;
}

/**
 * `project_bearing_to_pixel_fisheye` (`lens/model.rs`) in the y-down CV
 * camera frame — the caller has already applied the ADR-0011 camera-y
 * negation, exactly like the engine's `project_world_dir_to_pixel`. Equi­
 * distant mapping: `θ = acos(dz)` from the (normalized) bearing, cull
 * `θ > fov/2 + 1e-9` (the image-circle boundary), normalized radius
 * `(θ·dx/s, θ·dy/s)`, the SAME radtan polynomial composed on the ANGLE-domain
 * radius, then scale/offset. Defined past z = 0 (no behind-camera cull here —
 * the render wrapper's `z ≤ 1e-9` cull runs before the dispatch for every
 * model, `warp.rs:786`).
 */
function projectBearingToPixelFisheyeCv(
  p: LensParams,
  bx: number,
  by: number,
  bz: number
): [number, number] | null {
  const norm = Math.hypot(bx, by, bz);
  if (!Number.isFinite(norm) || norm <= 0) return null;
  const dx = bx / norm;
  const dy = by / norm;
  const dz = bz / norm;
  const theta = Math.acos(Math.min(1, Math.max(-1, dz)));
  const thetaMax = fisheyeThetaMaxRad(p);
  if (!Number.isFinite(theta) || theta > thetaMax + 1e-9) return null;
  const s = Math.hypot(dx, dy);
  let xu: number;
  let yu: number;
  if (s <= 1e-12) {
    xu = 0;
    yu = 0;
  } else {
    xu = (theta * dx) / s;
    yu = (theta * dy) / s;
  }
  const [xd, yd] = distortRadtan(p, xu, yu);
  // Fold guard (no practical frame disk — the image circle is this
  // model's coverage contract), matching the engine.
  if (!radtanUndistortedPointInDomain(p, xu, yu)) return null;
  return [p.cx + p.fx * xd, p.cy + p.fy * yd];
}

/**
 * `bearing_from_pixel_fisheye` (`lens/model.rs`) in the y-down CV camera
 * frame: unnormalize, undistort on the angle domain (the shared
 * residual-checked Newton loop), `r = √(xu² + yu²)` IS the angle θ
 * (equidistant `r = f·θ`), bearing `(sinθ/r·xu, sinθ/r·yu, cosθ)`. Pixels
 * outside the image circle (`r > fov/2 + 1e-9`) and pixels whose undistorted
 * point leaves the radtan valid domain (fold guard) return `null` — the
 * engine's coverage boundary.
 */
function bearingFromPixelFisheyeCv(p: LensParams, xPx: number, yPx: number): Vec3 | null {
  if (!Number.isFinite(xPx) || !Number.isFinite(yPx)) return null;
  const xd = (xPx - p.cx) / p.fx;
  const yd = (yPx - p.cy) / p.fy;
  // Residual-checked inversion: null = no converged preimage.
  const undistorted = undistortRadtan(p, xd, yd);
  if (!undistorted) return null;
  const [xu, yu] = undistorted;
  const r = Math.hypot(xu, yu);
  const thetaMax = fisheyeThetaMaxRad(p);
  if (!Number.isFinite(r) || r > thetaMax + 1e-9) return null;
  // Fold guard on the angle-domain undistorted point (mirror of the
  // engine's bearing_from_pixel_fisheye).
  if (!radtanUndistortedPointInDomain(p, xu, yu)) return null;
  if (r <= 1e-12) return [0, 0, 1];
  const st = Math.sin(r);
  const ct = Math.cos(r);
  const v: Vec3 = [(st * xu) / r, (st * yu) / r, ct];
  const n = Math.hypot(v[0], v[1], v[2]);
  if (!Number.isFinite(n) || n <= 0) return null;
  return [v[0] / n, v[1] / n, v[2] / n];
}

/**
 * `project_bearing_to_pixel_radtan` + the `project_world_dir_to_pixel`
 * wrapper (`render/warp.rs:748-806`): camera rotation transpose (+ viewpoint
 * ray/plane intersection when a translation exists), behind-camera cull
 * (`z ≤ 1e-9`), distort, bounds cull. Returns `null` exactly where the
 * engine returns `None` — these culls define coverage parity.
 */
export function projectWorldDirToPixel(args: {
  /** World-from-camera rotation (row-major). */
  rotWorldFromCam: number[][];
  intrinsics: CameraIntrinsics;
  imgW: number;
  imgH: number;
  wdir: Vec3;
  translation?: [number, number, number] | null;
  planeAxis: string;
}): [number, number] | null {
  const { rotWorldFromCam, intrinsics, imgW, imgH, wdir, translation, planeAxis } = args;
  let v: Vec3;
  if (translation) {
    const t = translation;
    const axisVal =
      planeAxis === "x" ? wdir[0] : planeAxis === "y" ? wdir[1] : wdir[2];
    void t;
    if (Math.abs(axisVal) < 1e-6) return null;
    const lambda = 1 / axisVal;
    if (lambda <= 0) return null;
    const pw: Vec3 = [wdir[0] * lambda, wdir[1] * lambda, wdir[2] * lambda];
    const d: Vec3 = [pw[0] - t[0], pw[1] - t[1], pw[2] - t[2]];
    // p_cam = R^T * (p_world - t)
    v = [
      rotWorldFromCam[0][0] * d[0] + rotWorldFromCam[1][0] * d[1] + rotWorldFromCam[2][0] * d[2],
      rotWorldFromCam[0][1] * d[0] + rotWorldFromCam[1][1] * d[1] + rotWorldFromCam[2][1] * d[2],
      rotWorldFromCam[0][2] * d[0] + rotWorldFromCam[1][2] * d[1] + rotWorldFromCam[2][2] * d[2],
    ];
    if (v[2] <= 1e-9) return null;
  } else {
    const rCw = [
      [rotWorldFromCam[0][0], rotWorldFromCam[1][0], rotWorldFromCam[2][0]],
      [rotWorldFromCam[0][1], rotWorldFromCam[1][1], rotWorldFromCam[2][1]],
      [rotWorldFromCam[0][2], rotWorldFromCam[1][2], rotWorldFromCam[2][2]],
    ];
    const vv: Vec3 = [
      rCw[0][0] * wdir[0] + rCw[0][1] * wdir[1] + rCw[0][2] * wdir[2],
      rCw[1][0] * wdir[0] + rCw[1][1] * wdir[1] + rCw[1][2] * wdir[2],
      rCw[2][0] * wdir[0] + rCw[2][1] * wdir[1] + rCw[2][2] * wdir[2],
    ];
    if (vv[2] <= 1e-9) return null;
    v = vv;
  }

  if (imgW === 0 || imgH === 0) return null;
  let sx: number;
  let sy: number;
  // Camera bearings are in the solver world frame (y-up); the lens model and
  // pinhole formula work in image pixels (y down). Negate camera y at this
  // boundary — matches the engine's `project_world_dir_to_pixel`. Skipping
  // the flip mirrors the rendered panorama.
  const vyDown = -v[1];
  if (intrinsics.kind === "lens") {
    const p = intrinsics.lens;
    if (
      !Number.isFinite(p.fx) ||
      !Number.isFinite(p.fy) ||
      p.fx <= 0 ||
      p.fy <= 0
    ) {
      return null;
    }
    if (isFisheyeEquidistant(p)) {
      // ADR-0022: the equidistant model consumes the full (y-negated)
      // bearing, not x/z — see projectBearingToPixelFisheyeCv.
      const mapped = projectBearingToPixelFisheyeCv(p, v[0], vyDown, v[2]);
      if (!mapped) return null;
      [sx, sy] = mapped;
    } else {
      const x = v[0] / v[2];
      const y = vyDown / v[2];
      // Radtan valid-domain guard (fold / tangential Jacobian +
      // practical frame disk): null exactly where the engine returns None.
      if (!radtanUndistortedPointInDomain(p, x, y)) return null;
      const [xd, yd] = distortRadtan(p, x, y);
      if (!radtanDistortedInPracticalFrame(p, xd, yd)) return null;
      sx = p.cx + p.fx * xd;
      sy = p.cy + p.fy * yd;
    }
  } else {
    const f = intrinsics.focalLengthPx;
    if (!Number.isFinite(f) || f <= 0) return null;
    const cx = (imgW - 1) * 0.5;
    const cy = (imgH - 1) * 0.5;
    sx = cx + f * (v[0] / v[2]);
    sy = cy + f * (vyDown / v[2]);
  }
  if (sx < 0 || sy < 0 || sx > imgW - 1 || sy > imgH - 1) return null;
  return [sx, sy];
}

/**
 * `bearing_from_pixel` (source pixel → camera-local bearing) — the iterative
 * direction; only used for CP-marker placement.
 */
export function bearingFromPixel(args: {
  intrinsics: CameraIntrinsics;
  imgW: number;
  imgH: number;
  xPx: number;
  yPx: number;
}): Vec3 | null {
  const { intrinsics, imgW, imgH, xPx, yPx } = args;
  if (imgW === 0 || imgH === 0) return null;
  if (!Number.isFinite(xPx) || !Number.isFinite(yPx)) return null;
  let x: number;
  let y: number;
  if (intrinsics.kind === "lens") {
    const p = intrinsics.lens;
    if (!Number.isFinite(p.fx) || !Number.isFinite(p.fy) || p.fx <= 0 || p.fy <= 0) {
      return null;
    }
    if (isFisheyeEquidistant(p)) {
      // ADR-0022: the equidistant model maps the pixel to a FULL unit
      // bearing (y-down CV frame) — see bearingFromPixelFisheyeCv. Outside
      // the image circle the engine returns no bearing at all.
      const vDown = bearingFromPixelFisheyeCv(p, xPx, yPx);
      if (!vDown) return null;
      return [vDown[0], -vDown[1], vDown[2]];
    }
    const xd = (xPx - p.cx) / p.fx;
    const yd = (yPx - p.cy) / p.fy;
    // Residual-checked inversion + valid-domain guard: null exactly
    // where the engine returns None (fold / dead zone / outside the
    // practical frame disk).
    const undistorted = undistortRadtan(p, xd, yd);
    if (!undistorted) return null;
    if (!radtanUndistortedPointInDomain(p, undistorted[0], undistorted[1])) return null;
    if (!radtanDistortedInPracticalFrame(p, xd, yd)) return null;
    [x, y] = undistorted;
  } else {
    const f = intrinsics.focalLengthPx;
    if (!Number.isFinite(f) || f <= 0) return null;
    const cx = (imgW - 1) * 0.5;
    const cy = (imgH - 1) * 0.5;
    x = (xPx - cx) / f;
    y = (yPx - cy) / f;
  }
  // y-up solver world: negate the pixel-space camera y (see
  // projectBearingToPixel above).
  const v: Vec3 = [x, -y, 1];
  const n = Math.hypot(v[0], v[1], v[2]);
  if (!Number.isFinite(n) || n <= 0) return null;
  return [v[0] / n, v[1] / n, v[2] / n];
}
