/** Geometry of the picture on the base canvas: where the photos lie, how the
 * view turns under the pointer, and how large a canvas a projection needs. */

import { borderToWorld } from "../../renderer/core/Renderer";
import type { Scene, SceneView } from "../../renderer/core/Scene";
import type { Mat3, ProjectionId, ProjectionSettings, Vec3 } from "../../renderer/math/projections";
import { bearingFromPixelForProjection } from "../../renderer/math/projections";
import type { Rect, Size } from "./viewport";

const DEG = 180 / Math.PI;

/** World direction → base pixels (edges are whole numbers), view turn included. */
export function worldToBase(view: SceneView, world: Vec3): [number, number] | null {
  const g = view.globalRot;
  const turned: Vec3 = [
    g[0][0] * world[0] + g[0][1] * world[1] + g[0][2] * world[2],
    g[1][0] * world[0] + g[1][1] * world[1] + g[1][2] * world[2],
    g[2][0] * world[0] + g[2][1] * world[1] + g[2][2] * world[2],
  ];
  const base = bearingFromPixelForProjection(
    view.projection as ProjectionId,
    view.settings as ProjectionSettings,
    view.baseW,
    view.baseH,
    turned,
    view.rectilinearHfovDeg,
    view.viewOffsetU,
    view.viewOffsetV,
  );
  return base ? [base[0] + 0.5, base[1] + 0.5] : null;
}

/**
 * The box around all photos on the base canvas, or null without photos. Photos
 * that wrap around or reach behind the projection give the whole canvas width.
 */
export function photoBounds(scene: Scene): Rect | null {
  const { baseW, baseH } = scene.view;
  let x0 = Infinity;
  let y0 = Infinity;
  let x1 = -Infinity;
  let y1 = -Infinity;
  const steps = 8;
  for (const image of scene.drawable()) {
    let previous: number | null = null;
    for (let i = 0; i <= steps * 4; i += 1) {
      const t = (i % steps) / steps;
      const side = Math.floor(i / steps) % 4;
      const [fx, fy] = [
        [t, 0],
        [1, t],
        [1 - t, 1],
        [0, 1 - t],
      ][side];
      const world = borderToWorld(image, fx, fy);
      const at = world && worldToBase(scene.view, world);
      if (!at || (previous !== null && Math.abs(at[0] - previous) > baseW / 2)) {
        x0 = 0;
        x1 = baseW;
        if (!at) {
          previous = null;
          continue;
        }
      }
      previous = at[0];
      x0 = Math.min(x0, at[0]);
      x1 = Math.max(x1, at[0]);
      y0 = Math.min(y0, at[1]);
      y1 = Math.max(y1, at[1]);
    }
  }
  if (!(x1 > x0) || !(y1 > y0)) return null;
  x0 = Math.max(0, x0);
  y0 = Math.max(0, y0);
  x1 = Math.min(baseW, x1);
  y1 = Math.min(baseH, y1);
  return x1 > x0 && y1 > y0 ? { x: x0, y: y0, width: x1 - x0, height: y1 - y0 } : null;
}

/**
 * Yaw and pitch (degrees) that bring the world direction `world` to the ray
 * `ray` of the canvas while the roll stays, so the picture follows the pointer
 * exactly. Where no pitch reaches the ray, the nearest one is taken.
 */
export function turnTo(
  world: Vec3,
  ray: Vec3,
  rollDeg: number,
  nearPitchDeg: number,
): [number, number] {
  const roll = rollDeg / DEG;
  // The global rotation is Ry(yaw) * Rx(pitch) * Rz(roll).
  const a: Vec3 = [
    Math.cos(roll) * world[0] - Math.sin(roll) * world[1],
    Math.sin(roll) * world[0] + Math.cos(roll) * world[1],
    world[2],
  ];
  const n =
    Math.hypot(ray[0], ray[1], ray[2]) / (Math.hypot(world[0], world[1], world[2]) || 1) || 1;
  const reach = Math.hypot(a[1], a[2]);
  const lift = reach > 1e-9 ? Math.min(1, Math.max(-1, ray[1] / n / reach)) : 0;
  const phase = Math.atan2(a[2], a[1]);
  const near = nearPitchDeg / DEG;
  const candidates = [Math.acos(lift) - phase, -Math.acos(lift) - phase].map((p) =>
    Math.atan2(Math.sin(p), Math.cos(p)),
  );
  const pitch = candidates.reduce((best, p) =>
    Math.abs(p - near) < Math.abs(best - near) ? p : best,
  );
  const z = Math.sin(pitch) * a[1] + Math.cos(pitch) * a[2];
  const yaw = Math.atan2(ray[0], ray[2]) - Math.atan2(a[0], z);
  return [Math.atan2(Math.sin(yaw), Math.cos(yaw)) * DEG, Math.min(89, Math.max(-89, pitch * DEG))];
}

export type ProjectionPlan = {
  projection: ProjectionId;
  size: Size;
  /** Only for the flat projection. */
  hfovDeg: number | null;
  /** Only for Vedutismo without a setting: 0 would be the flat projection. */
  compression: number | null;
  /** The photos on the planned canvas. */
  scene: Scene;
  crop: Rect;
};

/** The same photos on another canvas. */
export function sceneWithView(scene: Scene, view: SceneView): Scene {
  return Object.assign(Object.create(Object.getPrototypeOf(scene)) as Scene, scene, { view });
}

/**
 * Canvas and crop for the same photos in another projection. The canvas gets
 * the size at which the middle of the picture is as sharp as `density` says, in
 * pixels per radian, and the crop is the box around the photos.
 */
export function planProjection(
  scene: Scene,
  projection: ProjectionId,
  density = pixelsPerRadian(scene.view),
  maxSide = 16384,
): ProjectionPlan {
  const now = scene.view;
  const reach = photoReach(scene);
  let hfovDeg: number | null = null;
  let aspect = 1;
  if (projection === "spherical" || projection === "transverse_equirectangular") {
    aspect = 0.5;
  } else if (projection === "rectilinear") {
    // Wide enough for the photos, but no wider than the projection can show.
    hfovDeg = Math.min(150, Math.max(20, 2 * reach.x * DEG));
    aspect = Math.tan(between(reach.y, 10, 75)) / Math.tan(hfovDeg / 2 / DEG);
  } else if (FULL_TURN.has(projection)) {
    aspect = Math.tan(between(reach.y, 40, 80)) / Math.PI;
  }
  const compression =
    projection.endsWith("vedutismo") && now.settings.vedutismo_compression === 0 ? 0.25 : null;
  const settings =
    compression === null ? now.settings : { ...now.settings, vedutismo_compression: compression };
  const probe: SceneView = {
    ...now,
    projection,
    settings,
    rectilinearHfovDeg: hfovDeg ?? now.rectilinearHfovDeg,
    baseW: 4096,
    baseH: Math.max(2, Math.round(4096 * aspect)),
  };
  let width = (4096 * density) / Math.max(1e-6, pixelsPerRadian(probe));
  width = Math.min(width, maxSide, maxSide / aspect);
  const size = {
    width: Math.max(256, Math.round(width / 2) * 2),
    height: Math.max(128, Math.round((width * aspect) / 2) * 2),
  };
  const target = sceneWithView(scene, { ...probe, baseW: size.width, baseH: size.height });
  const bounds = photoBounds(target) ?? { x: 0, y: 0, ...size };
  const x = Math.floor(bounds.x);
  const y = Math.floor(bounds.y);
  return {
    projection,
    size,
    hfovDeg,
    compression,
    scene: target,
    crop: {
      x,
      y,
      width: Math.min(size.width - x, Math.ceil(bounds.width)),
      height: Math.min(size.height - y, Math.ceil(bounds.height)),
    },
  };
}

/** Projections whose canvas is a full turn wide and as high as we make it. */
const FULL_TURN = new Set<ProjectionId>([
  "cylindrical",
  "mercator",
  "transverse_cylindrical",
  "transverse_mercator",
]);

/** `angle` (radians) kept between two limits in degrees. */
function between(angle: number, lowDeg: number, highDeg: number): number {
  return Math.min(highDeg / DEG, Math.max(lowDeg / DEG, angle));
}

/** Sharpness in the middle of the canvas. */
export function pixelsPerRadian(view: SceneView): number {
  // The middle of a transverse canvas is not the middle of the view.
  if (view.projection.startsWith("transverse")) return view.baseW / (2 * Math.PI);
  const straight: SceneView = { ...view, globalRot: IDENTITY, viewOffsetU: 0, viewOffsetV: 0 };
  const angle = 0.01;
  const a = worldToBase(straight, [Math.sin(-angle), 0, Math.cos(angle)]);
  const b = worldToBase(straight, [Math.sin(angle), 0, Math.cos(angle)]);
  if (!a || !b) return view.baseW / (2 * Math.PI);
  const distance = Math.hypot(b[0] - a[0], b[1] - a[1]);
  return distance > 0 ? distance / (2 * angle) : view.baseW / (2 * Math.PI);
}

/** Largest angle from the middle of the view to any photo, sideways and up. */
function photoReach(scene: Scene): { x: number; y: number } {
  const g = scene.view.globalRot;
  let x = 0;
  let y = 0;
  for (const image of scene.drawable()) {
    for (const [fx, fy] of [
      [0, 0],
      [0.5, 0],
      [1, 0],
      [1, 0.5],
      [1, 1],
      [0.5, 1],
      [0, 1],
      [0, 0.5],
    ]) {
      const world = borderToWorld(image, fx, fy);
      if (!world) continue;
      const v = g.map((row) => row[0] * world[0] + row[1] * world[1] + row[2] * world[2]);
      x = Math.max(x, Math.abs(Math.atan2(v[0], v[2])));
      // Straight above the middle a flat picture reaches as high as here.
      y = Math.max(y, v[2] > 0 ? Math.abs(Math.atan2(v[1], v[2])) : Math.PI / 2);
    }
  }
  return { x, y };
}

const IDENTITY: Mat3 = [
  [1, 0, 0],
  [0, 1, 0],
  [0, 0, 1],
];
