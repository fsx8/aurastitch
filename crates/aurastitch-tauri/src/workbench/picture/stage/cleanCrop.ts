/** The largest crop without empty edges, from the geometry of the photos. */

import type { Scene } from "../../renderer/core/Scene";
import { projectWorldDirToPixel } from "../../renderer/math/lens";
import {
  worldDirForBaseOutput,
  type ProjectionId,
  type ProjectionSettings,
  type Vec3,
} from "../../renderer/math/projections";
import { photoBounds } from "./scenery";
import type { Rect } from "./viewport";

/**
 * The largest rectangle that the photos fill completely, in base pixels; with
 * an aspect (width / height), the largest of that shape. It is found on a grid
 * of `columns` cells and lies inside every filled cell, so it can be up to one
 * cell smaller than possible on each side, never larger. Null when no cell is
 * filled.
 */
export function cleanCrop(scene: Scene, aspect: number | null = null, columns = 384): Rect | null {
  const bounds = photoBounds(scene);
  if (!bounds) return null;
  const cols = Math.max(4, Math.min(columns, Math.floor(bounds.width)));
  const rows = Math.max(
    4,
    Math.min(columns, Math.floor(bounds.height), Math.round((cols * bounds.height) / bounds.width)),
  );
  const cellW = bounds.width / cols;
  const cellH = bounds.height / rows;
  const filled = coveredCells(scene, bounds, cols, rows);
  const cells = aspect
    ? largestOfShape(filled, cols, rows, (aspect * cellH) / cellW)
    : largestRectangle(filled, cols, rows);
  if (!cells) return null;
  const x0 = Math.ceil(bounds.x + cells.x * cellW - 1e-6);
  const y0 = Math.ceil(bounds.y + cells.y * cellH - 1e-6);
  const x1 = Math.floor(bounds.x + (cells.x + cells.width) * cellW + 1e-6);
  const y1 = Math.floor(bounds.y + (cells.y + cells.height) * cellH + 1e-6);
  return x1 > x0 && y1 > y0 ? { x: x0, y: y0, width: x1 - x0, height: y1 - y0 } : null;
}

/** 1 for each cell whose four corners lie in a photo. */
export function coveredCells(scene: Scene, bounds: Rect, cols: number, rows: number): Uint8Array {
  const { view } = scene;
  const g = view.globalRot;
  const photos = scene.drawable();
  const corners = new Uint8Array((cols + 1) * (rows + 1));
  // Neighbouring corners mostly lie in the same photo: try that one first.
  let last = 0;
  for (let row = 0; row <= rows; row += 1) {
    for (let col = 0; col <= cols; col += 1) {
      // The outer corners lie on the edge of the photos: look just inside.
      const x = bounds.x + ((0.002 + 0.996 * (col / cols)) * bounds.width - 0.5);
      const y = bounds.y + ((0.002 + 0.996 * (row / rows)) * bounds.height - 0.5);
      const ray = worldDirForBaseOutput(
        view.projection as ProjectionId,
        view.settings as ProjectionSettings,
        view.baseW,
        view.baseH,
        x,
        y,
        view.rectilinearHfovDeg,
        view.viewOffsetU,
        view.viewOffsetV,
      );
      const world: Vec3 = [
        g[0][0] * ray[0] + g[1][0] * ray[1] + g[2][0] * ray[2],
        g[0][1] * ray[0] + g[1][1] * ray[1] + g[2][1] * ray[2],
        g[0][2] * ray[0] + g[1][2] * ray[1] + g[2][2] * ray[2],
      ];
      for (let i = 0; i < photos.length; i += 1) {
        const k = (last + i) % photos.length;
        const photo = photos[k];
        if (
          projectWorldDirToPixel({
            rotWorldFromCam: photo.rotWorldFromCam,
            intrinsics: photo.intrinsics,
            imgW: photo.imgW,
            imgH: photo.imgH,
            wdir: world,
            translation: photo.translation,
            planeAxis: photo.planeAxis,
          })
        ) {
          corners[row * (cols + 1) + col] = 1;
          last = k;
          break;
        }
      }
    }
  }
  const filled = new Uint8Array(cols * rows);
  for (let row = 0; row < rows; row += 1) {
    for (let col = 0; col < cols; col += 1) {
      const at = row * (cols + 1) + col;
      filled[row * cols + col] =
        corners[at] & corners[at + 1] & corners[at + cols + 1] & corners[at + cols + 2];
    }
  }
  return filled;
}

/** The largest full rectangle of a 0/1 grid: heights of the columns above each
 * row, and a stack of rising heights. */
export function largestRectangle(filled: Uint8Array, cols: number, rows: number): Rect | null {
  const heights = new Int32Array(cols + 1);
  const stack = new Int32Array(cols + 1);
  let best: Rect | null = null;
  let bestArea = 0;
  for (let row = 0; row < rows; row += 1) {
    let depth = 0;
    for (let col = 0; col <= cols; col += 1) {
      if (col < cols) heights[col] = filled[row * cols + col] ? heights[col] + 1 : 0;
      while (depth > 0 && heights[stack[depth - 1]] >= heights[col]) {
        depth -= 1;
        const height = heights[stack[depth]];
        const left = depth > 0 ? stack[depth - 1] + 1 : 0;
        const area = height * (col - left);
        if (area > bestArea) {
          bestArea = area;
          best = { x: left, y: row - height + 1, width: col - left, height };
        }
      }
      stack[depth] = col;
      depth += 1;
    }
  }
  return best;
}

/** The largest full rectangle with the given width / height in cells, nearest
 * to the middle of the grid. */
export function largestOfShape(
  filled: Uint8Array,
  cols: number,
  rows: number,
  aspect: number,
): Rect | null {
  const sums = new Int32Array((cols + 1) * (rows + 1));
  for (let row = 0; row < rows; row += 1) {
    let line = 0;
    for (let col = 0; col < cols; col += 1) {
      line += filled[row * cols + col];
      sums[(row + 1) * (cols + 1) + col + 1] = sums[row * (cols + 1) + col + 1] + line;
    }
  }
  const place = (height: number): Rect | null => {
    const width = height * aspect;
    const w = Math.ceil(width - 1e-9);
    const h = Math.ceil(height - 1e-9);
    let best: Rect | null = null;
    let bestDistance = Infinity;
    for (let y = 0; y + h <= rows; y += 1) {
      for (let x = 0; x + w <= cols; x += 1) {
        const top = y * (cols + 1) + x;
        const bottom = top + h * (cols + 1);
        if (sums[bottom + w] - sums[bottom] - sums[top + w] + sums[top] !== w * h) continue;
        const distance = Math.hypot(x + w / 2 - cols / 2, y + h / 2 - rows / 2);
        if (distance < bestDistance) {
          bestDistance = distance;
          best = { x: x + (w - width) / 2, y: y + (h - height) / 2, width, height };
        }
      }
    }
    return best;
  };
  let low = 0;
  let high = Math.min(rows, cols / aspect);
  let best = place(high);
  if (best) return best;
  // A smaller rectangle fits wherever a larger one does.
  for (let i = 0; i < 12; i += 1) {
    const middle = (low + high) / 2;
    const found = place(middle);
    if (found) {
      best = found;
      low = middle;
    } else high = middle;
  }
  return best;
}
