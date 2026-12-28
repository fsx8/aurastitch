/** A spot of the panorama and the photos that show it. The rule is the one of
 * the backend (`seam_spots.rs`), so that small pictures can come straight from
 * the photos on the graphics card. Points are base pixels whose centre is a
 * whole number, as in a seam stroke. */

import type { Scene, SceneImage } from "../../renderer/core/Scene";
import { projectWorldDirToPixel } from "../../renderer/math/lens";
import {
  type ProjectionId,
  type ProjectionSettings,
  worldDirForBaseOutput,
} from "../../renderer/math/projections";
import type { Rect } from "../stage/viewport";

export type Point = { x: number; y: number };

/** One point for a click, a line for a drag. The size is not part of it. */
export type Spot = { points: Point[] };

/** More photos than this are no longer a choice. */
const MAX_PHOTOS = 8;
/** Limits of the backend: radius on the raster of the marks, and the size a
 * new raster may have. */
const MAX_RASTER_RADIUS = 512;
const MAX_RASTER_PIXELS = 16_000_000;
const MAX_DABS = 8000;

const WRAPS = new Set(["spherical", "cylindrical", "mercator", "vedutismo"]);

/** Where a point lies in a photo, or null where the photo does not show it. */
export function pixelInPhoto(
  scene: Scene,
  photo: SceneImage,
  x: number,
  y: number,
): [number, number] | null {
  const { view } = scene;
  if (y < -0.5 || y > view.baseH - 0.5) return null;
  let column = x;
  if (WRAPS.has(view.projection)) column = ((x % view.baseW) + view.baseW) % view.baseW;
  else if (x < -0.5 || x > view.baseW - 0.5) return null;
  const ray = worldDirForBaseOutput(
    view.projection as ProjectionId,
    view.settings as ProjectionSettings,
    view.baseW,
    view.baseH,
    column,
    y,
    view.rectilinearHfovDeg,
    view.viewOffsetU,
    view.viewOffsetV,
  );
  const g = view.globalRot;
  return projectWorldDirToPixel({
    rotWorldFromCam: photo.rotWorldFromCam,
    intrinsics: photo.intrinsics,
    imgW: photo.imgW,
    imgH: photo.imgH,
    wdir: [
      g[0][0] * ray[0] + g[1][0] * ray[1] + g[2][0] * ray[2],
      g[0][1] * ray[0] + g[1][1] * ray[1] + g[2][1] * ray[2],
      g[0][2] * ray[0] + g[1][2] * ray[1] + g[2][2] * ray[2],
    ],
    translation: photo.translation,
    planeAxis: photo.planeAxis,
  });
}

function samplesOf(spot: Spot, radius: number): Point[] {
  const { points } = spot;
  // A long line needs fewer samples at each of its places.
  const reach = points.length === 1 ? 5 : 2;
  const places = Math.min(points.length, 24);
  const samples: Point[] = [];
  for (let i = 0; i < places; i += 1) {
    const at = points[places === 1 ? 0 : Math.round((i * (points.length - 1)) / (places - 1))];
    for (let v = -reach; v <= reach; v += 1) {
      for (let u = -reach; u <= reach; u += 1) {
        if (u * u + v * v > reach * reach) continue;
        samples.push({ x: at.x + (u / reach) * radius, y: at.y + (v / reach) * radius });
      }
    }
  }
  return samples;
}

/** The photos that show at least half of the spot, best first: the most of it,
 * then the one that has it closest to its middle. */
export function photosAt(scene: Scene, spot: Spot, radius: number): number[] {
  const samples = samplesOf(spot, radius);
  const found: Array<{ id: number; seen: number; offCentre: number }> = [];
  for (const photo of scene.drawable()) {
    let seen = 0;
    let offCentre = 0;
    for (const sample of samples) {
      const at = pixelInPhoto(scene, photo, sample.x, sample.y);
      if (!at) continue;
      seen += 1;
      offCentre +=
        Math.hypot(at[0] - photo.imgW / 2, at[1] - photo.imgH / 2) /
        Math.hypot(photo.imgW, photo.imgH);
    }
    if (seen * 2 < samples.length || seen === 0) continue;
    found.push({ id: photo.id, seen, offCentre: offCentre / seen });
  }
  found.sort((a, b) => b.seen - a.seen || a.offCentre - b.offCentre || a.id - b.id);
  return found.slice(0, MAX_PHOTOS).map(({ id }) => id);
}

/** The photo that the seams use at the middle of the spot; null where no seams
 * are known. */
export function photoInUse(scene: Scene, spot: Spot): number | null {
  const map = scene.seamLabels;
  if (!map || map.labels.length !== map.width * map.height) return null;
  const { x, y } = spot.points[Math.floor(spot.points.length / 2)];
  const { baseW, baseH } = scene.view;
  const crop = scene.cropRect ?? { x: 0, y: 0, width: baseW, height: baseH };
  const column = Math.floor(((x + 0.5 - crop.x) / crop.width) * map.width);
  const row = Math.floor(((y + 0.5 - crop.y) / crop.height) * map.height);
  if (column < 0 || row < 0 || column >= map.width || row >= map.height) return null;
  const label = map.labels[row * map.width + column];
  return scene.getImage(label) ? label : null;
}

/** The box around the spot, in base pixels from edge to edge. */
export function boundsOf(spot: Spot, radius: number): Rect {
  let x0 = Infinity;
  let y0 = Infinity;
  let x1 = -Infinity;
  let y1 = -Infinity;
  for (const { x, y } of spot.points) {
    x0 = Math.min(x0, x);
    y0 = Math.min(y0, y);
    x1 = Math.max(x1, x);
    y1 = Math.max(y1, y);
  }
  return {
    x: x0 + 0.5 - radius,
    y: y0 + 0.5 - radius,
    width: x1 - x0 + 2 * radius,
    height: y1 - y0 + 2 * radius,
  };
}

/** The square with a little around the spot, for the small pictures. */
export function pictureOf(spot: Spot, radius: number): { x: number; y: number; radius: number } {
  const box = boundsOf(spot, radius);
  return {
    x: box.x + box.width / 2 - 0.5,
    y: box.y + box.height / 2 - 0.5,
    radius: Math.max(box.width, box.height) / 2,
  };
}

/** The line with points close enough that round dabs leave no gaps. */
export function dabsAlong(points: Point[], radius: number): Point[] {
  let length = 0;
  for (let i = 1; i < points.length; i += 1) {
    length += Math.hypot(points[i].x - points[i - 1].x, points[i].y - points[i - 1].y);
  }
  const spacing = Math.max(1, radius / 3, length / (MAX_DABS - points.length));
  const dabs = points.slice(0, 1);
  for (const next of points.slice(1)) {
    const last = dabs[dabs.length - 1];
    const steps = Math.floor(Math.hypot(next.x - last.x, next.y - last.y) / spacing);
    for (let i = 1; i <= steps; i += 1) {
      const t = i / steps;
      dabs.push({ x: last.x + (next.x - last.x) * t, y: last.y + (next.y - last.y) * t });
    }
  }
  const end = points[points.length - 1];
  const last = dabs[dabs.length - 1];
  if (end.x !== last.x || end.y !== last.y) dabs.push(end);
  return dabs;
}

type Canvas = { width: number; height: number };

/** The largest diameter a mark can have on this canvas. */
export function largestSpot(base: Canvas): number {
  const scale = Math.max(1, Math.sqrt((base.width * base.height) / MAX_RASTER_PIXELS));
  // The raster is rounded down, and an older one may be up to the full size.
  return Math.floor(2 * MAX_RASTER_RADIUS * scale * 0.995);
}

/** The largest one where marks exist already; their raster keeps its size. */
export function largestSpotOn(base: Canvas, marksWidth: number | null): number {
  const free = largestSpot(base);
  if (!marksWidth || marksWidth > base.width) return free;
  return Math.min(free, Math.floor((2 * MAX_RASTER_RADIUS * base.width * 0.995) / marksWidth));
}

/** A spot about as large as a person in the picture. */
export function usualSpot(crop: Canvas, largest: number): number {
  const size = Math.min(crop.width, crop.height) * 0.16;
  return Math.min(largest, Math.max(20, Math.round(size / 10) * 10));
}
