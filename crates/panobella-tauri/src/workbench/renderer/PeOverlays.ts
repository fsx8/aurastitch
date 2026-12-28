/**
 * Overlay layer: numbered image markers, bounding
 * outlines, horizon + grid, center crosshair + triangle handle, crop rect,
 * CP markers with connecting lines, and the seams/wires line modes.
 *
 * Rendered imperatively into one SVG host — no React on the frame path. The
 * geometry uses the same math as the renderer (worldToCanvasUv; the
 * source-pixel → ray direction is the iterative one, fine for hundreds of
 * points). Overlays never trigger IPC.
 */

import type { PanobellaProjectV1, CpListEntry } from "../../app/types";
import { cpChipColor, cpPairNumbering } from "../cpColors";
import type { SeamStroke } from "../panoramaEditor/seam/seamTool";
import { imageCenterWorld } from "./core/Renderer";
import type { SceneImage } from "./core/Scene";
import { bearingFromPixel } from "./math/lens";
import { normalize3, yawPitchDegForWorldDir, type Vec3 } from "./math/projections";
import type { PeEngine } from "./PeEngine";

const SVG_NS = "http://www.w3.org/2000/svg";

export type OverlayData = {
  project: PanobellaProjectV1 | null;
  showGrid: boolean;
  gridDensity: number;
  showHorizon: boolean;
  showMarkers: boolean;
  showOutlines: boolean;
  showCropRect: boolean;
  /** seams mode draws footprint-boundary lines (fallback look); wires mode
   * draws the per-image viewport outlines. When a fresh
   * SeamMap label map is live the GL display pass draws the real seam
   * boundaries and the SVG fallback lines are skipped. */
  lineMode: "none" | "seams" | "wires";
  /** True when the renderer consumed a SeamMap label map this frame
   * (supplied by the canvas; not a window prop). */
  hasSeamMap?: boolean;
  /** Crop corner handles + rectilinear FoV edge boxes are drawn (and
   * gesture-active) only when the view is crop-editable. */
  cropEditable?: boolean;
  /** CP markers. `controlPoints` carries the `cp_list` entries with
   * the on-demand residuals and draws numbered chips; `null`/absent keeps
   * the E4 raw-project fallback. */
  showControlPoints: boolean;
  controlPoints?: CpListEntry[] | null;
  /** Grid-assistant coverage gaps: missing grid positions drawn
   * as dashed rectangles (the capture QA overlay). Absent/empty = off. */
  gridMissing?: Array<{
    yawDeg: number;
    pitchDeg: number;
    yawStepDeg: number;
    pitchStepDeg: number;
  }> | null;
  /** Leaves out the crosshair and its handle (the fitted stage has none). */
  plain?: boolean;
  /** Seam-constraint raster overlay (ADR-0032): the tinted
   * base-canvas PNG (from `seam_constraint_get_overlay`) placed through the
   * engine's base→canvas affine map. Drawn UNDER the other overlay layers so
   * strokes read against the seam view. */
  constraintOverlay?: {
    url: string;
    width: number;
    height: number;
  } | null;
  /** The in-flight seam stroke's dabs (live feedback before the IPC commit
   * lands). Erase dabs draw hollow. */
  pendingSeamStroke?: SeamStroke | null;
};

export class PeOverlayRenderer {
  private host: SVGSVGElement | null = null;
  private layer: SVGGElement | null = null;

  attach(host: SVGSVGElement): void {
    this.host = host;
    const layer = document.createElementNS(SVG_NS, "g");
    layer.setAttribute("data-testid", "pe-overlay-layer");
    host.appendChild(layer);
    this.layer = layer;
  }

  detach(): void {
    if (this.host && this.layer) this.host.removeChild(this.layer);
    this.layer = null;
    this.host = null;
  }

  render(engine: PeEngine, data: OverlayData): void {
    const layer = this.layer;
    if (!layer) return;
    while (layer.firstChild) layer.removeChild(layer.firstChild);
    const canvas = engine.canvasElement;
    if (!canvas) return;
    const W = canvas.clientWidth;
    const H = canvas.clientHeight;
    if (W <= 0 || H <= 0) return;

    const add = (el: SVGElement): void => {
      layer.appendChild(el);
    };
    const line = (x1: number, y1: number, x2: number, y2: number, cls: string): void => {
      const el = document.createElementNS(SVG_NS, "line");
      el.setAttribute("x1", String(x1));
      el.setAttribute("y1", String(y1));
      el.setAttribute("x2", String(x2));
      el.setAttribute("y2", String(y2));
      el.setAttribute("class", cls);
      add(el);
    };
    const polyline = (points: Array<[number, number]>, cls: string, close: boolean): void => {
      if (points.length < 2) return;
      const el = document.createElementNS(SVG_NS, close ? "polygon" : "polyline");
      el.setAttribute(
        "points",
        points.map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(" "),
      );
      el.setAttribute("class", cls);
      add(el);
    };

    const toCanvas = (world: Vec3): [number, number] | null => {
      const uv = engine.worldToCanvasUvPublic(normalize3(world));
      if (!uv) return null;
      return [uv[0] * W, uv[1] * H];
    };

    // ---- seam-constraint raster (under every other overlay layer) ----
    // The affine uses RAW window coordinates, so a panned wrapping view
    // places the primary copy partly off-canvas; the wrapped tiles (whole
    // base-width translates) cover the rest and keep dabs aligned with the
    // raster across the ±180° seam.
    const affine = engine.baseCanvasAffine();
    const wrapOffsets = affine ? engine.baseWrapCopyOffsets(affine) : [];
    if (data.constraintOverlay && affine) {
      const [a, b, c, d, e, f] = affine;
      for (const [dx, dy] of wrapOffsets) {
        const img = document.createElementNS(SVG_NS, "image");
        img.setAttribute("href", data.constraintOverlay.url);
        img.setAttribute("width", String(data.constraintOverlay.width));
        img.setAttribute("height", String(data.constraintOverlay.height));
        img.setAttribute("transform", `matrix(${a} ${b} ${c} ${d} ${e + dx} ${f + dy})`);
        img.setAttribute("preserveAspectRatio", "none");
        img.setAttribute("class", "pe-overlay-constraints");
        img.setAttribute("data-testid", "pe-overlay-constraints");
        add(img);
      }
    }
    // Pending seam stroke (live feedback while the drag is in flight). Dabs
    // are stored on the wrapped base grid, so each dab is drawn at every
    // on-canvas wrap copy (the painted position is one of them).
    if (data.pendingSeamStroke && affine) {
      const [a, b, c, d, e, f] = affine;
      const toCanvasPx = (x: number, y: number): [number, number] => [
        a * x + c * y + e,
        b * x + d * y + f,
      ];
      const group = document.createElementNS(SVG_NS, "g");
      group.setAttribute("data-testid", "pe-overlay-seam-pending");
      for (const dab of data.pendingSeamStroke.dabs) {
        for (const [dx, dy] of wrapOffsets) {
          const [x, y] = toCanvasPx(dab.x, dab.y);
          const cx = x + dx;
          const cy = y + dy;
          const r = Math.max(1.5, data.pendingSeamStroke.radius * 0.5);
          if (cx < -r || cx > W + r || cy < -r || cy > H + r) continue;
          const circle = document.createElementNS(SVG_NS, "circle");
          circle.setAttribute("cx", cx.toFixed(1));
          circle.setAttribute("cy", cy.toFixed(1));
          circle.setAttribute("r", String(r));
          circle.setAttribute(
            "class",
            data.pendingSeamStroke.erase ? "pe-overlay-seam-dab-erase" : "pe-overlay-seam-dab",
          );
          group.appendChild(circle);
        }
      }
      add(group);
    }

    // ---- horizon (pitch-0 great circle) + grid ----
    if (data.showHorizon) {
      let penDown = false;
      let current: Array<[number, number]> = [];
      for (let i = 0; i <= 144; i++) {
        const yaw = (i / 144) * Math.PI * 2 - Math.PI;
        const world: Vec3 = [Math.sin(yaw), 0, Math.cos(yaw)];
        const c = toCanvas(world);
        if (c) {
          current.push(c);
          penDown = true;
        } else if (penDown) {
          if (current.length > 1) polyline(current, "pe-overlay-horizon", false);
          current = [];
          penDown = false;
        }
      }
      if (current.length > 1) polyline(current, "pe-overlay-horizon", false);
    }
    if (data.showGrid) {
      const density = Math.max(2, data.gridDensity);
      // Vertical alignment lines at yaw multiples.
      for (let g = 0; g < density; g++) {
        const yaw = (g / density) * Math.PI * 2 - Math.PI;
        const pts: Array<[number, number]> = [];
        for (let i = 0; i <= 48; i++) {
          const pitch = (i / 48) * Math.PI - Math.PI / 2;
          const cp = Math.cos(pitch);
          const c = toCanvas([cp * Math.sin(yaw), Math.sin(pitch), cp * Math.cos(yaw)]);
          if (c) pts.push(c);
        }
        polyline(pts, "pe-overlay-grid", false);
      }
      // Horizontal (pitch) lines.
      const pitchLines = Math.max(1, Math.round(density / 2));
      for (let g = 1; g < pitchLines; g++) {
        const pitch = (g / pitchLines) * Math.PI - Math.PI / 2;
        const pts: Array<[number, number]> = [];
        for (let i = 0; i <= 96; i++) {
          const yaw = (i / 96) * Math.PI * 2 - Math.PI;
          const cp = Math.cos(pitch);
          const c = toCanvas([cp * Math.sin(yaw), Math.sin(pitch), cp * Math.cos(yaw)]);
          if (c) pts.push(c);
        }
        if (pts.length > 1) polyline(pts, "pe-overlay-grid", false);
      }
    }

    // ---- grid coverage gaps ----
    if (data.gridMissing?.length) {
      for (const cell of data.gridMissing) {
        const halfYaw = (cell.yawStepDeg / 3) * (Math.PI / 180);
        const halfPitch = (cell.pitchStepDeg / 3) * (Math.PI / 180);
        const yaw = cell.yawDeg * (Math.PI / 180);
        const pitch = cell.pitchDeg * (Math.PI / 180);
        const corners: Array<[number, number]> = [];
        for (const [dy, dp] of [
          [-1, -1],
          [1, -1],
          [1, 1],
          [-1, 1],
        ] as const) {
          const cy = Math.cos(pitch + dp * halfPitch);
          const world: Vec3 = [
            cy * Math.sin(yaw + dy * halfYaw),
            Math.sin(pitch + dp * halfPitch),
            cy * Math.cos(yaw + dy * halfYaw),
          ];
          const c = toCanvas(world);
          if (c) corners.push(c);
        }
        if (corners.length === 4) {
          const rect = document.createElementNS(SVG_NS, "polygon");
          rect.setAttribute(
            "points",
            corners.map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(" "),
          );
          rect.setAttribute("class", "pe-overlay-grid-missing");
          rect.setAttribute("data-testid", "pe-overlay-grid-missing");
          add(rect);
        }
      }
    }

    // ---- per-image outlines + numbered markers ----
    const drawOutlines = data.showOutlines || data.lineMode !== "none";
    const svgSeamFallback = data.lineMode === "seams" && !data.hasSeamMap;
    data.project?.images.forEach((projectImage, index) => {
      const image = engine.scene.getImage(projectImage.id);
      if (!image || !image.enabled || !image.visible) return;
      if (drawOutlines) {
        const outline = imageOutlineCanvas(engine, image);
        if (outline)
          polyline(outline, svgSeamFallback ? "pe-overlay-seam" : "pe-overlay-outline", true);
      }
      if (data.showMarkers) {
        const c = toCanvas(imageCenterWorld(image));
        if (c) {
          const group = document.createElementNS(SVG_NS, "g");
          group.setAttribute("class", "pe-overlay-marker");
          const circle = document.createElementNS(SVG_NS, "circle");
          circle.setAttribute("cx", String(c[0]));
          circle.setAttribute("cy", String(c[1]));
          circle.setAttribute("r", "8");
          group.appendChild(circle);
          const label = document.createElementNS(SVG_NS, "text");
          label.setAttribute("x", String(c[0]));
          label.setAttribute("y", String(c[1] + 3.5));
          label.textContent = String(index + 1);
          group.appendChild(label);
          add(group);
        }
      }
    });

    // ---- control-point markers + connecting lines ----
    // When the window supplied `cp_list` entries the markers carry
    // per-pair numbers + the identity colors shared with the CP editor and
    // table dock; without them the E4 raw-project fallback applies.
    if (data.showControlPoints && data.project) {
      const listed = data.controlPoints;
      if (listed && listed.length > 0) {
        const nums = cpPairNumbering(
          listed.map((cp) => ({ image_i: cp.image_i, image_j: cp.image_j })),
        );
        for (let position = 0; position < listed.length; position += 1) {
          const cp = listed[position];
          if (cp.enabled === false) continue;
          const imgI = engine.scene.getImage(cp.image_i);
          const imgJ = engine.scene.getImage(cp.image_j);
          if (!imgI || !imgJ) continue;
          const wi = pixelToWorld(imgI, cp.point_i[0], cp.point_i[1]);
          const wj = pixelToWorld(imgJ, cp.point_j[0], cp.point_j[1]);
          if (!wi || !wj) continue;
          const ci = toCanvas(wi);
          const cj = toCanvas(wj);
          if (!ci || !cj) continue;
          line(ci[0], ci[1], cj[0], cj[1], "pe-overlay-cp-line");
          const num = nums[position];
          const color = cpChipColor(
            Math.min(cp.image_i, cp.image_j),
            Math.max(cp.image_i, cp.image_j),
            num,
          );
          for (const c of [ci, cj]) {
            const group = document.createElementNS(SVG_NS, "g");
            group.setAttribute("class", "pe-overlay-cp-marker");
            const dot = document.createElementNS(SVG_NS, "circle");
            dot.setAttribute("cx", String(c[0]));
            dot.setAttribute("cy", String(c[1]));
            dot.setAttribute("r", "4.5");
            dot.setAttribute("fill", color);
            group.appendChild(dot);
            const label = document.createElementNS(SVG_NS, "text");
            label.setAttribute("x", String(c[0]));
            label.setAttribute("y", String(c[1] + 3));
            label.textContent = String(num);
            group.appendChild(label);
            add(group);
          }
        }
      } else {
        const cps = data.project.control_points;
        if (cps && cps.version === 1) {
          for (const cp of cps.points) {
            if (cp.enabled === false) continue;
            const imgI = engine.scene.getImage(cp.image_i);
            const imgJ = engine.scene.getImage(cp.image_j);
            if (!imgI || !imgJ) continue;
            const wi = pixelToWorld(imgI, cp.point_i[0], cp.point_i[1]);
            const wj = pixelToWorld(imgJ, cp.point_j[0], cp.point_j[1]);
            if (!wi || !wj) continue;
            const ci = toCanvas(wi);
            const cj = toCanvas(wj);
            if (!ci || !cj) continue;
            line(ci[0], ci[1], cj[0], cj[1], "pe-overlay-cp-line");
            for (const c of [ci, cj]) {
              const el = document.createElementNS(SVG_NS, "circle");
              el.setAttribute("cx", String(c[0]));
              el.setAttribute("cy", String(c[1]));
              el.setAttribute("r", "2.5");
              el.setAttribute("class", "pe-overlay-cp-dot");
              add(el);
            }
          }
        }
      }
    }

    // ---- center crosshair + triangle handle ----
    if (!data.plain) {
      const cx = W / 2;
      const cy = H / 2;
      line(cx - 14, cy, cx + 14, cy, "pe-overlay-crosshair");
      line(cx, cy - 14, cx, cy + 14, "pe-overlay-crosshair");
      const ring = document.createElementNS(SVG_NS, "circle");
      ring.setAttribute("cx", String(cx));
      ring.setAttribute("cy", String(cy));
      ring.setAttribute("r", "5");
      ring.setAttribute("class", "pe-overlay-crosshair");
      add(ring);
      // Triangle handle below the crosshair (the yaw/center drag target).
      const tri = document.createElementNS(SVG_NS, "polygon");
      const ty = H - 8;
      tri.setAttribute("points", `${cx - 5},${ty - 7} ${cx + 5},${ty - 7} ${cx},${ty}`);
      tri.setAttribute("class", "pe-overlay-triangle");
      add(tri);
    }

    // ---- crop rect + handles ----
    if (data.showCropRect && engine.scene.cropRect) {
      const rect = engine.scene.cropRect;
      const uv = engine.cropRectToCanvas(rect);
      if (uv) {
        const box = document.createElementNS(SVG_NS, "rect");
        box.setAttribute("x", String(uv[0] * W));
        box.setAttribute("y", String(uv[1] * H));
        box.setAttribute("width", String((uv[2] - uv[0]) * W));
        box.setAttribute("height", String((uv[3] - uv[1]) * H));
        box.setAttribute("class", "pe-overlay-crop");
        add(box);
        if (data.cropEditable) {
          for (const [hx, hy] of [
            [uv[0], uv[1]],
            [uv[2], uv[1]],
            [uv[0], uv[3]],
            [uv[2], uv[3]],
          ]) {
            const handle = document.createElementNS(SVG_NS, "rect");
            handle.setAttribute("x", String(hx * W - 3));
            handle.setAttribute("y", String(hy * H - 3));
            handle.setAttribute("width", "6");
            handle.setAttribute("height", "6");
            handle.setAttribute("class", "pe-overlay-crop-handle");
            handle.dataset.cropHandle =
              hx < 0.5 && hy < 0.5 ? "tl" : hx >= 0.5 && hy < 0.5 ? "tr" : hx < 0.5 ? "bl" : "br";
            add(handle);
          }
        }
      }
    }
    // ---- rectilinear FoV edge boxes (drag toward the center narrows) ----
    if (data.cropEditable && engine.scene.view.projection === "rectilinear") {
      for (const hx of [1, W - 11]) {
        const handle = document.createElementNS(SVG_NS, "rect");
        handle.setAttribute("x", String(hx));
        handle.setAttribute("y", String(H / 2 - 9));
        handle.setAttribute("width", "10");
        handle.setAttribute("height", "18");
        handle.setAttribute("class", "pe-overlay-fov-handle");
        add(handle);
      }
    }
  }
}

/** Image border polygon in canvas coordinates (exact iterative pixel→ray). */
function imageOutlineCanvas(engine: PeEngine, image: SceneImage): Array<[number, number]> | null {
  const canvas = engine.canvasElement;
  if (!canvas) return null;
  const W = canvas.clientWidth;
  const H = canvas.clientHeight;
  const steps = 12;
  const pts: Array<[number, number]> = [];
  const push = (fx: number, fy: number): void => {
    const world = pixelToWorld(image, fx * (image.imgW - 1), fy * (image.imgH - 1));
    if (!world) return;
    const uv = engine.worldToCanvasUvPublic(normalize3(world));
    if (!uv) return;
    pts.push([uv[0] * W, uv[1] * H]);
  };
  for (let i = 0; i < steps; i++) push(i / steps, 0);
  for (let i = 0; i < steps; i++) push(1, i / steps);
  for (let i = 0; i < steps; i++) push(1 - i / steps, 1);
  for (let i = 0; i < steps; i++) push(0, 1 - i / steps);
  return pts.length >= 3 ? pts : null;
}

/** Source pixel → world direction (the iterative direction; §2-8). */
export function pixelToWorld(image: SceneImage, xPx: number, yPx: number): Vec3 | null {
  const bearing = bearingFromPixel({
    intrinsics: image.intrinsics,
    imgW: image.imgW,
    imgH: image.imgH,
    xPx,
    yPx,
  });
  if (!bearing) return null;
  const r = image.rotWorldFromCam;
  return [
    r[0][0] * bearing[0] + r[0][1] * bearing[1] + r[0][2] * bearing[2],
    r[1][0] * bearing[0] + r[1][1] * bearing[1] + r[1][2] * bearing[2],
    r[2][0] * bearing[0] + r[2][1] * bearing[1] + r[2][2] * bearing[2],
  ];
}

/** The horizon pitch of a world direction (debug/label helper). */
export function worldPitchDeg(world: Vec3): number {
  return yawPitchDegForWorldDir(world)[1];
}
