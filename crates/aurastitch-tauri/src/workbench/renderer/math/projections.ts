/**
 * TS port of the engine's output-projection math.
 *
 * 1:1 port of `crates/aurastitch-core/src/render/warp.rs`:
 * - `world_dir_for_base_output_f64_with_settings_and_offsets` (out-pixel →
 *   world direction, all 13 projections, compression + view offsets),
 * - `bearing_from_pixel_for_projection_with_settings_and_offsets` (world
 *   direction → out-pixel; the picking inverse, round-trip-tested in Rust),
 * - `yaw_pitch_deg_for_world_dir` (`panorama.rs`),
 * - the transverse/down rotations (fixed matrices from
 *   `rotation_matrix_from_yaw_pitch_roll_deg(0, ±90, 0)`).
 *
 * Conventions that are observable and must not drift:
 * +Z forward / +X right / +Y up; pixel-center/(W-1) denominators; view
 * offsets apply in UV space before any rotation; the global/view rotation
 * applies as its transpose to output directions. Frame fixtures (GLSL
 * readback + engine comparisons) gate this module — never waive one.
 */

/** Row-major 3x3 matrix `m[row][col]` (matches `CameraPose.rotation`). */
export type Mat3 = [
  [number, number, number],
  [number, number, number],
  [number, number, number],
];
export type Vec3 = [number, number, number];

/** The 13 engine projections (`Projection` in `aurastitch-core/src/types.rs`). */
export type ProjectionId =
  | "spherical"
  | "cylindrical"
  | "mercator"
  | "transverse_equirectangular"
  | "transverse_cylindrical"
  | "transverse_mercator"
  | "rectilinear"
  | "circular_fisheye"
  | "fullframe_fisheye"
  | "vedutismo"
  | "transverse_vedutismo"
  | "stereographic"
  | "stereographic_down";

/** `panorama::ProjectionSettingsV1` (all four compression sliders, 0..1). */
export type ProjectionSettings = {
  equirectangular_compression: number;
  cylindrical_compression: number;
  mercator_compression: number;
  vedutismo_compression: number;
};

export const DEFAULT_PROJECTION_SETTINGS: ProjectionSettings = {
  equirectangular_compression: 0,
  cylindrical_compression: 0,
  mercator_compression: 0,
  vedutismo_compression: 0,
};

/** Dropdown order; values = `ProjectionId`, labels via i18n. */
export const PROJECTION_DROPDOWN_ORDER: ProjectionId[] = [
  "rectilinear",
  "cylindrical",
  "spherical",
  "circular_fisheye",
  "fullframe_fisheye",
  "stereographic",
  "stereographic_down",
  "mercator",
  "vedutismo",
  "transverse_equirectangular",
  "transverse_cylindrical",
  "transverse_mercator",
  "transverse_vedutismo",
];

const TAU = Math.PI * 2;
const HALF_PI = Math.PI * 0.5;

// ---- fixed transverse rotations (rot_x_90 / rot_x_m90 in warp.rs) ----

/** `rot_x_90()` = yaw/pitch/roll (0, 90, 0). */
export const ROT_X_90: Mat3 = [
  [1, 0, 0],
  [0, 0, -1],
  [0, 1, 0],
];
/** `rot_x_m90()` = yaw/pitch/roll (0, -90, 0). */
export const ROT_X_M90: Mat3 = [
  [1, 0, 0],
  [0, 0, 1],
  [0, -1, 0],
];

export function transpose3(m: Mat3): Mat3 {
  return [
    [m[0][0], m[1][0], m[2][0]],
    [m[0][1], m[1][1], m[2][1]],
    [m[0][2], m[1][2], m[2][2]],
  ];
}

export function mulMatVec(m: Mat3, v: Vec3): Vec3 {
  return [
    m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
    m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
    m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
  ];
}

export function normalize3(v: Vec3): Vec3 {
  const n = Math.hypot(v[0], v[1], v[2]);
  if (!(n > 0) || !Number.isFinite(n)) return [0, 0, 1];
  return [v[0] / n, v[1] / n, v[2] / n];
}

// ---- UV helpers (warp.rs fract01 / wrap01_inclusive / offsets / compression) ----

function fract01(x: number): number {
  if (!Number.isFinite(x)) return 0;
  const f = x - Math.floor(x);
  return f < 0 ? f + 1 : f;
}

function wrap01Inclusive(x: number): number {
  if (!Number.isFinite(x)) return 0;
  if (x >= 0 && x <= 1) return Math.min(1, Math.max(0, x));
  return fract01(x);
}

function clamp01(v: number): number {
  if (!Number.isFinite(v)) return 0;
  return Math.min(1, Math.max(0, v));
}

function projectionWrapsU(projection: ProjectionId): boolean {
  switch (projection) {
    case "spherical":
    case "cylindrical":
    case "mercator":
    case "transverse_equirectangular":
    case "transverse_cylindrical":
    case "transverse_mercator":
    case "vedutismo":
    case "transverse_vedutismo":
      return true;
    default:
      return false;
  }
}

/** `apply_view_offsets_forward_uv` — forward (ray-gen) direction. */
function applyViewOffsetsForwardUv(
  projection: ProjectionId,
  u: number,
  v: number,
  offU: number,
  offV: number
): [number, number] {
  const ou = Number.isFinite(offU) ? offU : 0;
  const ov = Number.isFinite(offV) ? offV : 0;
  const nu = projectionWrapsU(projection)
    ? wrap01Inclusive(u + ou)
    : Math.min(1, Math.max(0, u + ou));
  const nv = Math.min(1, Math.max(0, v + ov));
  return [nu, nv];
}

/** `apply_view_offsets_inverse_uv` — picking direction. */
function applyViewOffsetsInverseUv(
  projection: ProjectionId,
  u: number,
  v: number,
  offU: number,
  offV: number
): [number, number] {
  const ou = Number.isFinite(offU) ? offU : 0;
  const ov = Number.isFinite(offV) ? offV : 0;
  const nu = projectionWrapsU(projection) ? wrap01Inclusive(u - ou) : u - ou;
  return [nu, v - ov];
}

/** `compression_pow`: 0..1 → 1..4. */
function compressionPow(compression01: number): number {
  return 1 + 3 * clamp01(compression01);
}

/** `t_apply_compression`. */
function tApplyCompression(t: number, compression01: number): number {
  const p = compressionPow(compression01);
  const s = t < 0 ? -1 : 1;
  return s * Math.pow(Math.abs(t), p);
}

/** `t_invert_compression`. */
function tInvertCompression(n: number, compression01: number): number {
  const p = compressionPow(compression01);
  const s = n < 0 ? -1 : 1;
  return s * Math.pow(Math.abs(n), 1 / p);
}

/** `y_max_for_aspect`. */
function yMaxForAspect(baseW: number, baseH: number): number {
  const w = Math.max(1, baseW);
  const h = Math.max(1, baseH);
  return (h / w) * Math.PI;
}

/**
 * Out-pixel (base coordinates, f64) → world direction. Exact port of
 * `world_dir_for_base_output_f64_with_settings_and_offsets`.
 *
 * `x`/`y` are base output pixel coordinates (already including the crop
 * offset when the caller renders the cropped region); `offU`/`offV` are the
 * stored `editor.view_offset_u/v`.
 */
export function worldDirForBaseOutput(
  projection: ProjectionId,
  settings: ProjectionSettings,
  baseW: number,
  baseH: number,
  x: number,
  y: number,
  rectilinearHfovDeg: number,
  offU: number,
  offV: number
): Vec3 {
  const w = Math.max(2, baseW) - 1;
  const h = Math.max(2, baseH) - 1;
  const u0 = clamp01(x / w);
  const v0 = clamp01(y / h);
  const [u, v] = applyViewOffsetsForwardUv(projection, u0, v0, offU, offV);

  const xEff = u * w;
  const yEff = v * h;
  const t = (0.5 - v) * 2;

  switch (projection) {
    case "spherical": {
      const lon = (u - 0.5) * TAU;
      const tn = tApplyCompression(t, settings.equirectangular_compression);
      const lat = tn * HALF_PI;
      const slon = Math.sin(lon);
      const clon = Math.cos(lon);
      const slat = Math.sin(lat);
      const clat = Math.cos(lat);
      return [clat * slon, slat, clat * clon];
    }
    case "cylindrical": {
      const lon = (u - 0.5) * TAU;
      const tn = tApplyCompression(t, settings.cylindrical_compression);
      const yv = tn * yMaxForAspect(baseW, baseH);
      return [Math.sin(lon), yv, Math.cos(lon)];
    }
    case "mercator": {
      const lon = (u - 0.5) * TAU;
      const tn = tApplyCompression(t, settings.mercator_compression);
      const yv = tn * yMaxForAspect(baseW, baseH);
      const lat = 2 * Math.atan(Math.exp(yv)) - HALF_PI;
      const slon = Math.sin(lon);
      const clon = Math.cos(lon);
      const slat = Math.sin(lat);
      const clat = Math.cos(lat);
      return [clat * slon, slat, clat * clon];
    }
    case "transverse_equirectangular": {
      const d = worldDirForBaseOutput(
        "spherical",
        settings,
        baseW,
        baseH,
        xEff,
        yEff,
        rectilinearHfovDeg,
        0,
        0
      );
      return mulMatVec(transpose3(ROT_X_90), d);
    }
    case "transverse_cylindrical": {
      const d = worldDirForBaseOutput(
        "cylindrical",
        settings,
        baseW,
        baseH,
        xEff,
        yEff,
        rectilinearHfovDeg,
        0,
        0
      );
      return mulMatVec(transpose3(ROT_X_90), d);
    }
    case "transverse_mercator": {
      const d = worldDirForBaseOutput(
        "mercator",
        settings,
        baseW,
        baseH,
        xEff,
        yEff,
        rectilinearHfovDeg,
        0,
        0
      );
      return mulMatVec(transpose3(ROT_X_90), d);
    }
    case "rectilinear": {
      const hfov = (rectilinearHfovDeg * Math.PI) / 180;
      const tanHalfH = Math.tan(hfov * 0.5);
      const aspect = Math.max(1, baseH) / Math.max(1, baseW);
      const tanHalfV = tanHalfH * aspect;
      const nx = (u - 0.5) * 2;
      const ny = (0.5 - v) * 2;
      return [nx * tanHalfH, ny * tanHalfV, 1];
    }
    case "circular_fisheye":
    case "fullframe_fisheye": {
      const cx = (Math.max(1, baseW) - 1) * 0.5;
      const cy = (Math.max(1, baseH) - 1) * 0.5;
      const dx = xEff - cx;
      const dy = yEff - cy;
      const rPx =
        projection === "circular_fisheye"
          ? (Math.max(1, Math.min(baseW, baseH)) - 1) * 0.5
          : Math.max(
              1e-9,
              Math.sqrt(
                (Math.max(1, baseW) - 1) ** 2 + (Math.max(1, baseH) - 1) ** 2
              ) / 2
            );
      const x = dx / rPx;
      const y = -dy / rPx;
      const r = Math.hypot(x, y);
      const theta = r * HALF_PI;
      if (r <= 1e-12) return [0, 0, 1];
      const st = Math.sin(theta);
      const ct = Math.cos(theta);
      return [st * (x / r), st * (y / r), ct];
    }
    case "stereographic": {
      const aspect = Math.max(1, baseH) / Math.max(1, baseW);
      const nx = (u - 0.5) * 2;
      const ny = (0.5 - v) * 2;
      const x = nx;
      const y = ny * aspect;
      const s2 = x * x + y * y;
      const denom = 1 + s2;
      return [(2 * x) / denom, (2 * y) / denom, (1 - s2) / denom];
    }
    case "stereographic_down": {
      const d = worldDirForBaseOutput(
        "stereographic",
        settings,
        baseW,
        baseH,
        xEff,
        yEff,
        rectilinearHfovDeg,
        0,
        0
      );
      return mulMatVec(ROT_X_90, d);
    }
    case "vedutismo":
    case "transverse_vedutismo": {
      const aspect = Math.max(1, baseH) / Math.max(1, baseW);
      const nx = (u - 0.5) * 2;
      const ny = (0.5 - v) * 2;
      const x = nx;
      const y = ny * aspect;
      const d = 4 * clamp01(settings.vedutismo_compression);
      const s = x * x + y * y;
      const disc = 1 + s * (1 - d * d);
      const sqrtDisc = Math.sqrt(Math.max(0, disc));
      const z = (-s * d + sqrtDisc) / (s + 1);
      const denom = Math.max(1e-12, d + z);
      const vec: Vec3 = [x * denom, y * denom, z];
      return projection === "transverse_vedutismo"
        ? mulMatVec(transpose3(ROT_X_90), vec)
        : vec;
    }
  }
}

/**
 * World direction (view space) → out-pixel (base coordinates). Exact port of
 * `bearing_from_pixel_for_projection_with_settings_and_offsets` — the picking
 * inverse. Returns `null` exactly where the Rust returns `None` (behind-camera
 * rectilinear, pole-degenerate fisheye, Mercator clamp, vedutismo denominator).
 */
export function bearingFromPixelForProjection(
  projection: ProjectionId,
  settings: ProjectionSettings,
  baseW: number,
  baseH: number,
  wdirView: Vec3,
  rectilinearHfovDeg: number,
  offU: number,
  offV: number
): [number, number] | null {
  const w = Math.max(2, baseW) - 1;
  const h = Math.max(2, baseH) - 1;

  const finishUv = (uRaw: number, vRaw: number): [number, number] => {
    const [u0, v0] = applyViewOffsetsInverseUv(
      projection,
      uRaw,
      vRaw,
      offU,
      offV
    );
    return [u0 * w, v0 * h];
  };

  switch (projection) {
    case "spherical": {
      const lon = Math.atan2(wdirView[0], wdirView[2]);
      const norm = Math.hypot(wdirView[0], wdirView[1], wdirView[2]);
      const lat = Math.asin(wdirView[1] / norm);
      const u = lon / TAU + 0.5;
      const latNorm = Math.min(1, Math.max(-1, lat / HALF_PI));
      const t = tInvertCompression(
        latNorm,
        settings.equirectangular_compression
      );
      const v = 0.5 - t * 0.5;
      return finishUv(u, v);
    }
    case "cylindrical": {
      const lon = Math.atan2(wdirView[0], wdirView[2]);
      const denom = Math.hypot(wdirView[0], wdirView[2]);
      if (denom <= 1e-12) return null;
      const yv = wdirView[1] / denom;
      const yMax = yMaxForAspect(baseW, baseH);
      const yNorm = Math.min(1, Math.max(-1, yv / yMax));
      const t = tInvertCompression(yNorm, settings.cylindrical_compression);
      const u = lon / TAU + 0.5;
      const v = 0.5 - t * 0.5;
      return finishUv(u, v);
    }
    case "mercator": {
      const lon = Math.atan2(wdirView[0], wdirView[2]);
      const norm = Math.hypot(wdirView[0], wdirView[1], wdirView[2]);
      const lat = Math.asin(wdirView[1] / norm);
      const tLat = Math.tan(Math.PI * 0.25 + lat * 0.5);
      if (tLat <= 0) return null;
      const yv = Math.log(tLat);
      const yMax = yMaxForAspect(baseW, baseH);
      const yNorm = Math.min(1, Math.max(-1, yv / yMax));
      const t = tInvertCompression(yNorm, settings.mercator_compression);
      const u = lon / TAU + 0.5;
      const v = 0.5 - t * 0.5;
      return finishUv(u, v);
    }
    case "transverse_equirectangular": {
      const wdir = mulMatVec(ROT_X_90, wdirView);
      return bearingFromPixelForProjection(
        "spherical",
        settings,
        baseW,
        baseH,
        wdir,
        rectilinearHfovDeg,
        offU,
        offV
      );
    }
    case "transverse_cylindrical": {
      const wdir = mulMatVec(ROT_X_90, wdirView);
      return bearingFromPixelForProjection(
        "cylindrical",
        settings,
        baseW,
        baseH,
        wdir,
        rectilinearHfovDeg,
        offU,
        offV
      );
    }
    case "transverse_mercator": {
      const wdir = mulMatVec(ROT_X_90, wdirView);
      return bearingFromPixelForProjection(
        "mercator",
        settings,
        baseW,
        baseH,
        wdir,
        rectilinearHfovDeg,
        offU,
        offV
      );
    }
    case "rectilinear": {
      if (wdirView[2] <= 1e-9) return null;
      const hfov = (rectilinearHfovDeg * Math.PI) / 180;
      const tanHalfH = Math.tan(hfov * 0.5);
      const aspect = Math.max(1, baseH) / Math.max(1, baseW);
      const tanHalfV = tanHalfH * aspect;
      const nx = wdirView[0] / (wdirView[2] * tanHalfH);
      const ny = wdirView[1] / (wdirView[2] * tanHalfV);
      const u = nx * 0.5 + 0.5;
      const v = 0.5 - ny * 0.5;
      return finishUv(u, v);
    }
    case "circular_fisheye":
    case "fullframe_fisheye": {
      const norm = Math.hypot(wdirView[0], wdirView[1], wdirView[2]);
      if (norm <= 0) return null;
      const d: Vec3 = [wdirView[0] / norm, wdirView[1] / norm, wdirView[2] / norm];
      const theta = Math.acos(Math.min(1, Math.max(-1, d[2])));
      const r = theta / HALF_PI;
      const s = Math.hypot(d[0], d[1]);
      if (s <= 1e-12) return finishUv(0.5, 0.5);
      const x = (d[0] / s) * r;
      const y = (d[1] / s) * r;
      const rPx =
        projection === "circular_fisheye"
          ? (Math.max(1, Math.min(baseW, baseH)) - 1) * 0.5
          : Math.max(
              1e-9,
              Math.sqrt(
                (Math.max(1, baseW) - 1) ** 2 + (Math.max(1, baseH) - 1) ** 2
              ) / 2
            );
      const u = 0.5 + (x * rPx) / w;
      const v = 0.5 - (y * rPx) / h;
      return finishUv(u, v);
    }
    case "stereographic": {
      const norm = Math.hypot(wdirView[0], wdirView[1], wdirView[2]);
      if (norm <= 0) return null;
      const d: Vec3 = [wdirView[0] / norm, wdirView[1] / norm, wdirView[2] / norm];
      if (1 + d[2] <= 1e-12) return null;
      const x = d[0] / (1 + d[2]);
      const y = d[1] / (1 + d[2]);
      const aspect = Math.max(1, baseH) / Math.max(1, baseW);
      const nx = x;
      const ny = y / aspect;
      const u = nx * 0.5 + 0.5;
      const v = 0.5 - ny * 0.5;
      return finishUv(u, v);
    }
    case "stereographic_down": {
      const wdir = mulMatVec(ROT_X_M90, wdirView);
      return bearingFromPixelForProjection(
        "stereographic",
        settings,
        baseW,
        baseH,
        wdir,
        rectilinearHfovDeg,
        offU,
        offV
      );
    }
    case "vedutismo":
    case "transverse_vedutismo": {
      let d = wdirView;
      if (projection === "transverse_vedutismo") {
        d = mulMatVec(ROT_X_90, d);
      }
      if (d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= 0) return null;
      const dn = normalize3(d);
      const dist = 4 * clamp01(settings.vedutismo_compression);
      const denom = dist + dn[2];
      if (denom <= 1e-12) return null;
      const x = dn[0] / denom;
      const y = dn[1] / denom;
      const aspect = Math.max(1, baseH) / Math.max(1, baseW);
      const nx = x;
      const ny = y / aspect;
      const u = nx * 0.5 + 0.5;
      const v = 0.5 - ny * 0.5;
      return finishUv(u, v);
    }
  }
}

/**
 * `panorama::yaw_pitch_deg_for_world_dir` — the closed-form recenter math
 * (clicked bearing → view yaw/pitch).
 */
export function yawPitchDegForWorldDir(worldDir: Vec3): [number, number] {
  const d = normalize3(worldDir);
  const yaw = Math.atan2(-d[0], Math.hypot(d[1], d[2]));
  const pitch = Math.atan2(d[1], d[2]);
  return [(yaw * 180) / Math.PI, (pitch * 180) / Math.PI];
}

/**
 * Global-rotation application exactly like the engine: the rotation matrix
 * applies as its transpose to output directions
 * (`final_render_quality.rs:751-756`), then the result is normalized.
 */
export function applyGlobalRotation(
  globalRot: Mat3,
  wdirView: Vec3
): Vec3 {
  return normalize3(mulMatVec(transpose3(globalRot), wdirView));
}
