/**
 * PE engine controller: owns the Scene/ViewModel/Renderer, the
 * gesture table, and the settle path. Non-React by design —
 * pointer events mutate refs and request rAF; React only sees settled values
 * through callbacks.
 *
 * State-semantics split (§5): view-local pan/zoom/roll/recenter NEVER write
 * project state and never enter undo; semantic actions (straighten, crop,
 * FoV, projection, per-image drag) commit debounced through the existing
 * commands.
 */

import type { ProjectStateResponse } from "../../app/types";
import {
  rotationMatrixFromYawPitchRollDeg,
  yawPitchRollDegFromRotationMatrix,
  type RotationMatrix3,
} from "../math/euler";
import type { SeamStroke, SeamStrokeAccumulator } from "../panoramaEditor/seam/seamTool";
import { createSeamStrokeAccumulator } from "../panoramaEditor/seam/seamTool";
import { Renderer, imageCenterWorld } from "./core/Renderer";
import { Scene, type DisplayMode, type SceneImage } from "./core/Scene";
import { ViewModel } from "./core/ViewModel";
import type { WebGL2 } from "./gl/backend";
import {
  applyLivePoseDelta,
  applyProjectToScene,
  imageSizeRegistry,
  type RenderExtras,
} from "./interop";
import { projectWorldDirToPixel } from "./math/lens";
import {
  bearingFromPixelForProjection,
  mulMatVec,
  worldDirForBaseOutput,
  yawPitchDegForWorldDir,
  type ProjectionId,
  type ProjectionSettings,
  type Vec3,
} from "./math/projections";
import { mulMat, transpose3 } from "./math/rotation";
import { TextureCache } from "./textures";

export type PeEngineCallbacks = {
  /** Debounced per-image pose commit (yaw/pitch/roll degrees). */
  onPoseCommit: (imageId: number, yawDeg: number, pitchDeg: number, rollDeg: number) => void;
  /** Debounced global rotation commit (straighten/center tools). */
  onGlobalRotationCommit: (yawDeg: number, pitchDeg: number, rollDeg: number) => void;
  /** Debounced crop rect commit (base coordinates). */
  onCropCommit: (rect: { x: number; y: number; width: number; height: number } | null) => void;
  /** Rectilinear FoV commit (edge handles). */
  onRectHfovCommit: (hfovDeg: number) => void;
  /** Color sampler pick: output uv at the click, crop-adjusted
   * — the same coordinate space the WB/HDR dropper commands take. */
  onSamplePick?: (u: number, v: number) => void;
  /** Seam-tool stroke commit (seam-editing E2): ONE callback per pointer
   * stroke (drag) — stroke-level undo coalescing happens backend-side. */
  onSeamStrokeCommit?: (stroke: SeamStroke) => void;
  /** Settled values for React (zoom label, drag state, mode). */
  onSettledChange: (settled: PeSettledState) => void;
  /** Settle path: fetch one engine frame at the matching view. */
  onSettleFrame: () => void;
  /** A live frame was requested: the settle overlay (if shown) must yield. */
  onLiveFrame: () => void;
  /** WebGL2 context lost (UI flips to the compat path). */
  onContextLost: () => void;
  /** WebGL2 context restored (UI may return to the live path). */
  onContextRestored: () => void;
};

export type PeSettledState = {
  zoom: number;
  draggingImageId: number | null;
  interacting: boolean;
};

type Gesture =
  | { kind: "pan"; grabUv: [number, number]; lastUv: [number, number] }
  | { kind: "viewRoll"; center: [number, number]; startAngle: number; startRoll: number }
  | { kind: "image"; imageId: number; lastWorld: Vec3 }
  | {
      kind: "crop";
      handle: "move" | "tl" | "tr" | "bl" | "br";
      startRect: CropRect;
      startUv: [number, number];
      baseW: number;
      baseH: number;
    }
  | { kind: "fovHandle"; startHfov: number; startDist: number }
  | { kind: "centerTriangle"; grabWorld: Vec3 }
  | { kind: "rollTool"; lastX: number }
  | { kind: "seamStroke"; accumulator: SeamStrokeAccumulator };

export type CropRect = { x: number; y: number; width: number; height: number };

const POSE_COMMIT_DEBOUNCE_MS = 400;
const SETTLE_DEBOUNCE_MS = 550;

export class PeEngine {
  readonly scene = new Scene();
  readonly viewModel = new ViewModel();
  renderer: Renderer | null = null;
  private textures: TextureCache | null = null;
  private canvas: HTMLCanvasElement | null = null;
  private gesture: Gesture | null = null;
  private poseCommitTimer: number | null = null;
  private settleTimer: number | null = null;
  private disposed = false;
  /** Instrumentation for the R-2 "no React state on the pointer path" test. */
  pointerEvents = 0;

  constructor(private callbacks: PeEngineCallbacks) {}

  get textureCache(): TextureCache | null {
    return this.textures;
  }

  attach(canvas: HTMLCanvasElement, gl: WebGL2 | null): void {
    this.canvas = canvas;
    if (gl) {
      this.textures = new TextureCache(gl, undefined, undefined, (imageId, width, height) => {
        imageSizeRegistry.set(imageId, [width, height]);
        const image = this.scene.getImage(imageId);
        if (image && (image.imgW !== width || image.imgH !== height)) {
          image.imgW = width;
          image.imgH = height;
          this.renderer?.requestFrame();
        }
      });
      this.renderer = new Renderer(canvas, this.scene, this.viewModel, this.textures);
      this.renderer.onContextLost = () => {
        this.callbacks.onSettledChange(this.settled());
        this.callbacks.onContextLost();
      };
      this.renderer.onContextRestored = () => {
        // The old texture handles belong to the lost context: drop them so
        // the lazy loader re-uploads from the cached sources (a restore that
        // leaves stale handles can never actually resume live rendering).
        this.textures?.dispose();
        this.textures = new TextureCache(gl, undefined, undefined, (imageId, width, height) => {
          imageSizeRegistry.set(imageId, [width, height]);
          const image = this.scene.getImage(imageId);
          if (image && (image.imgW !== width || image.imgH !== height)) {
            image.imgW = width;
            image.imgH = height;
            this.renderer?.requestFrame();
          }
        });
        this.primeTextures();
        this.callbacks.onSettledChange(this.settled());
        this.callbacks.onContextRestored();
      };
      this.primeTextures();
    }
  }

  /** Kick proxy uploads for visible images (bounded long edge per §8). */
  private primeTextures(): void {
    if (!this.textures) return;
    for (const image of this.scene.drawable()) {
      void this.textures.ensure({ imageId: image.id, maxDimension: 2048 }).then((texture) => {
        if (texture) this.renderer?.requestFrame();
      });
    }
  }

  syncProject(
    projectState: ProjectStateResponse | null,
    extras: RenderExtras | null,
    hiddenImageIds: Set<number> | null,
  ): void {
    if (!projectState) return;
    applyProjectToScene(this.scene, projectState.project, extras, hiddenImageIds);
    this.primeTextures();
    this.renderer?.requestFrame();
  }

  setDisplayMode(mode: DisplayMode): void {
    this.scene.displayMode = mode;
    this.renderer?.requestFrame();
  }

  setExposureScale(scale: number): void {
    this.scene.exposureScale = scale;
    this.renderer?.requestFrame();
  }

  settled(): PeSettledState {
    return {
      zoom: this.viewModel.zoom,
      draggingImageId: this.gesture?.kind === "image" ? this.gesture.imageId : null,
      interacting: this.gesture !== null,
    };
  }

  /** The canvas the engine is attached to (overlay geometry). */
  get canvasElement(): HTMLCanvasElement | null {
    return this.canvas;
  }

  /** Public world → canvas-uv (used by the overlay renderer). */
  worldToCanvasUvPublic(world: Vec3): [number, number] | null {
    const canvas = this.canvas;
    if (!canvas) return null;
    const uv = this.worldToCanvasImpl(world, true);
    if (!uv) return null;
    return [uv[0], uv[1]];
  }

  /**
   * Crop rect (base coords) → canvas uv box [x0,y0,x1,y1]; null when fully
   * off-view. The rect may extend beyond the canvas on non-wrapping
   * projections — clamped to a sane range for drawing.
   */
  cropRectToCanvas(rect: {
    x: number;
    y: number;
    width: number;
    height: number;
  }): [number, number, number, number] | null {
    const view = this.scene.view;
    const corners: Array<[number, number]> = [
      [rect.x, rect.y],
      [rect.x + rect.width, rect.y],
      [rect.x, rect.y + rect.height],
      [rect.x + rect.width, rect.y + rect.height],
    ];
    let x0 = Infinity;
    let y0 = Infinity;
    let x1 = -Infinity;
    let y1 = -Infinity;
    for (const [bx, by] of corners) {
      const ray = worldDirForBaseOutput(
        view.projection as ProjectionId,
        view.settings as ProjectionSettings,
        view.baseW,
        view.baseH,
        bx,
        by,
        view.rectilinearHfovDeg,
        view.viewOffsetU,
        view.viewOffsetV,
      );
      const world = transposeMulVec(view.globalRot, ray);
      const uv = this.worldToCanvasImpl(world, true);
      if (!uv) continue;
      x0 = Math.min(x0, uv[0]);
      y0 = Math.min(y0, uv[1]);
      x1 = Math.max(x1, uv[0]);
      y1 = Math.max(y1, uv[1]);
    }
    if (x0 === Infinity) return null;
    return [Math.max(-1, x0), Math.max(-1, y0), Math.min(2, x1), Math.min(2, y1)];
  }

  /** World → raw canvas uv (pan/zoom window coordinates; NO wrap, NO
   * on-canvas cull). Raw uvs may lie far outside [0,1] — that is the point:
   * the base-canvas affine and wrapped overlay copies need the true window
   * position, which the wrapping of `worldToCanvasImpl` destroys. */
  private worldToCanvasRaw(world: Vec3): [number, number] | null {
    const view = this.scene.view;
    const composite = mulMat(this.viewModel.viewRotationMatrix(), view.globalRot);
    const viewDir = transposeMulVec(transpose3(composite), world);
    const base = bearingFromPixelForProjection(
      view.projection as ProjectionId,
      view.settings as ProjectionSettings,
      view.baseW,
      view.baseH,
      viewDir,
      view.rectilinearHfovDeg,
      view.viewOffsetU,
      view.viewOffsetV,
    );
    if (!base) return null;
    // Texel-center convention, matching the GL forward map: canvas pixel x
    // has v_uv = (x + 0.5)/cw, and basePx = uv*W - 0.5 (engine integer grid).
    return [
      ((base[0] + 0.5) / Math.max(1, view.baseW) - 0.5 - this.viewModel.panU) *
        this.viewModel.zoom +
        0.5,
      ((base[1] + 0.5) / Math.max(1, view.baseH) - 0.5 - this.viewModel.panV) *
        this.viewModel.zoom +
        0.5,
    ];
  }

  private worldToCanvasImpl(world: Vec3, wrapU: boolean): [number, number] | null {
    const raw = this.worldToCanvasRaw(world);
    if (!raw) return null;
    let u = raw[0];
    const v = raw[1];
    if (wrapU && this.wrapsU()) {
      u = ((u % 1) + 1) % 1;
    }
    if (u < -0.02 || u > 1.02 || v < -0.02 || v > 1.02) return null;
    return [u, v];
  }

  // ---- view-local helpers (never project state) ----

  /**
   * Canvas pixel → base-uv, undoing only pan/zoom. This is the renderer's
   * uv-window map (the same inverse the shader applies before ray-gen), NOT
   * an authoring-coordinate transform: view-local rotation is applied after
   * this step in the forward chain, so seam/sampler authoring must go
   * through `canvasPxToBasePx` (full chain) instead.
   */
  private canvasPxToBaseUv(x: number, y: number): [number, number] {
    const canvas = this.canvas!;
    const u = (x + 0.5) / Math.max(1, canvas.clientWidth);
    const v = (y + 0.5) / Math.max(1, canvas.clientHeight);
    return [
      (u - 0.5) / this.viewModel.zoom + 0.5 + this.viewModel.panU,
      (v - 0.5) / this.viewModel.zoom + 0.5 + this.viewModel.panV,
    ];
  }

  /**
   * Canvas pixel → project base-canvas pixels (the seam/sampler authoring
   * grid, texel-center: basePx = uv*W - 0.5, the same convention the
   * constraint raster uses).
   *
   * authored base coordinates must undo the FULL
   * view-local transform, not only pan/zoom. Chain (the inverse of the
   * renderer's base→canvas forward map):
   *   canvas px → world through the full picking chain (`canvasPxToWorld`,
   *   pan/zoom undone first, then world = (V·G)ᵀ·ray — view rotation
   *   included), then ray_base = G·world, then `bearingFromPixelForProjection`
   *   on ray_base. The G·world step cancels the global rotation (world
   *   already carries Gᵀ, so ray_base = Vᵀ·ray_window): the stored base
   *   canvas is un-rotated, so the authored pixel is invariant to G and
   *   depends only on the view-local rotation + window. `u` then wraps
   *   modulo baseW on wrapping projections so strokes across the ±180° seam
   *   land on the correct wrapped column.
   *
   * Returns null where the world direction has no base pixel (behind-camera
   * rectilinear, pole-degenerate fisheye …) — callers skip the sample.
   */
  private canvasPxToBasePx(x: number, y: number): [number, number] | null {
    const view = this.scene.view;
    const world = this.canvasPxToWorld(x, y);
    if (!world) return null;
    const ray = mulMatVec(view.globalRot, world);
    const base = bearingFromPixelForProjection(
      view.projection as ProjectionId,
      view.settings as ProjectionSettings,
      view.baseW,
      view.baseH,
      ray,
      view.rectilinearHfovDeg,
      view.viewOffsetU,
      view.viewOffsetV,
    );
    if (!base) return null;
    let bx = base[0];
    if (this.wrapsU()) {
      const w = Math.max(1, view.baseW);
      bx = ((bx % w) + w) % w;
    }
    return [bx, base[1]];
  }

  /** Canvas pixel → project base uv on the texel-center grid (basePx =
   * uv*W - 0.5), sharing the authoring chain with the seam tool. */
  private canvasPxToBaseUvWrapped(x: number, y: number): [number, number] | null {
    const base = this.canvasPxToBasePx(x, y);
    if (!base) return null;
    const view = this.scene.view;
    return [(base[0] + 0.5) / Math.max(1, view.baseW), (base[1] + 0.5) / Math.max(1, view.baseH)];
  }

  /** The in-flight seam stroke (for the live overlay's pending-dab circles);
   * null while no stroke gesture is active. */
  get activeSeamStroke(): SeamStroke | null {
    const gesture = this.gesture;
    return gesture?.kind === "seamStroke" ? gesture.accumulator.stroke() : null;
  }

  /**
   * Affine map from base-canvas pixels to canvas pixels, as an SVG
   * `matrix(a,b,c,d,e,f)` (u = a·x + c·y + e, v = b·x + d·y + f), derived
   * from three mapped corners of the base rect. Exact for the identity view
   * and for pan/zoom/roll (affine in canvas space); an approximation for the
   * projection's base-plane curvature at extreme zoom-out — the same class of
   * approximation as the crop-rect box overlay.
   *
   * The corner fits use RAW (unwrapped, unculled) canvas uvs, so the map
   * stays exact for panned wrapping views: the primary copy may sit partly
   * off-canvas and the seam raster/dab overlay draws the wrapped copies
   * translated by whole base widths (k·baseW in x). Consumers draw copies
   * via `baseWrapCopies`.
   */
  baseCanvasAffine(): [number, number, number, number, number, number] | null {
    const canvas = this.canvas;
    if (!canvas || canvas.clientWidth <= 0 || canvas.clientHeight <= 0) return null;
    const view = this.scene.view;
    const map = (bx: number, by: number): [number, number] | null => {
      const ray = worldDirForBaseOutput(
        view.projection as ProjectionId,
        view.settings as ProjectionSettings,
        view.baseW,
        view.baseH,
        bx,
        by,
        view.rectilinearHfovDeg,
        view.viewOffsetU,
        view.viewOffsetV,
      );
      const world = transposeMulVec(view.globalRot, ray);
      const uv = this.worldToCanvasRaw(world);
      if (!uv) return null;
      return [uv[0] * canvas.clientWidth, uv[1] * canvas.clientHeight];
    };
    const p0 = map(-0.5, -0.5);
    const px = map(view.baseW - 0.5, -0.5);
    const py = map(-0.5, view.baseH - 0.5);
    if (!p0 || !px || !py) return null;
    const w = view.baseW;
    const h = view.baseH;
    const a = (px[0] - p0[0]) / w;
    const b = (px[1] - p0[1]) / w;
    const c = (py[0] - p0[0]) / h;
    const d = (py[1] - p0[1]) / h;
    return [a, b, c, d, p0[0], p0[1]];
  }

  /**
   * Horizontal translate offsets (in canvas px: (k·a·baseW, k·b·baseW)) for
   * the wrapped copies of a base-anchored overlay that land on the canvas.
   * Always includes k = 0; only k = 0 for non-wrapping projections, so
   * consumers draw exactly the visible tiles and nothing else.
   */
  baseWrapCopyOffsets(
    affine: [number, number, number, number, number, number],
  ): Array<[number, number]> {
    const canvas = this.canvas;
    if (!canvas) return [[0, 0]];
    const [a, b, c, d, e, f] = affine;
    if (!this.wrapsU()) return [[0, 0]];
    const W = canvas.clientWidth;
    const H = canvas.clientHeight;
    const w = this.scene.view.baseW;
    const h = this.scene.view.baseH;
    const offsets: Array<[number, number]> = [];
    for (let k = -4; k <= 4; k += 1) {
      const dx = k * a * w;
      const dy = k * b * w;
      // Bounding box of this copy: the four base-rect corners mapped
      // through the affine with the offset applied.
      const xs = [e + dx, e + dx + a * w, e + dx + c * h, e + dx + c * h + a * w];
      const ys = [f + dy, f + dy + b * w, f + dy + d * h, f + dy + d * h + b * w];
      const x0 = Math.min(...xs);
      const x1 = Math.max(...xs);
      const y0 = Math.min(...ys);
      const y1 = Math.max(...ys);
      if (x1 < -2 || x0 > W + 2 || y1 < -2 || y0 > H + 2) continue;
      offsets.push([dx, dy]);
    }
    return offsets;
  }

  /** Canvas pixel → world bearing (full inverse chain, view-local applied).
   * on wrapping projections the pan window can extend past the ±180°
   * base edge; the ray generator clamps out-of-range base px, so the window
   * uv wraps BEFORE the ray conversion (the bearing of u=1.3 is the bearing
   * of u=0.3) and the picked world stays the one the user sees. */
  canvasPxToWorld(x: number, y: number): Vec3 | null {
    const view = this.scene.view;
    const [bu, bv] = this.canvasPxToBaseUv(x, y);
    const buEff = this.wrapsU() ? ((bu % 1) + 1) % 1 : bu;
    const ray = worldDirForBaseOutput(
      view.projection as ProjectionId,
      view.settings as ProjectionSettings,
      view.baseW,
      view.baseH,
      buEff * view.baseW - 0.5,
      bv * view.baseH - 0.5,
      view.rectilinearHfovDeg,
      view.viewOffsetU,
      view.viewOffsetV,
    );
    const composite = mulMat(this.viewModel.viewRotationMatrix(), view.globalRot);
    return transposeMulVec(composite, ray);
  }

  private wrapsU(): boolean {
    return [
      "spherical",
      "cylindrical",
      "mercator",
      "transverse_equirectangular",
      "transverse_cylindrical",
      "transverse_mercator",
      "vedutismo",
      "transverse_vedutismo",
    ].includes(this.scene.view.projection);
  }

  // ---- gesture table (§5) ----

  onPointerDown(event: {
    button: number;
    x: number;
    y: number;
    shift: boolean;
    tool: PeTool;
    /** Crop/FOV edge handles are active only in editable views. */
    cropEditable?: boolean;
    /** Seam-tool state (seam-editing E2): present only while the guard
     * allows painting (the window computes it; the engine stays pure). */
    seam?: { imageId: number; erase: boolean; radius: number };
  }): void {
    if (this.disposed) return;
    this.pointerEvents += 1;
    const world = this.canvasPxToWorld(event.x, event.y);

    if (event.button === 2 || (event.button === 0 && event.shift)) {
      // Right-drag / shift-drag: view-local roll about the view axis.
      const canvas = this.canvas!;
      this.gesture = {
        kind: "viewRoll",
        center: [canvas.clientWidth / 2, canvas.clientHeight / 2],
        startAngle: Math.atan2(event.y - canvas.clientHeight / 2, event.x - canvas.clientWidth / 2),
        startRoll: this.viewModel.rollDeg,
      };
      return;
    }
    if (event.button !== 0 || world === null) return;

    // 0b. Seam tool (seam-editing E2): the whole canvas is the paint surface
    // (right-drag/shift roll above still navigate). The gesture batches the
    // drag into ONE stroke committed on pointer-up. Base px come from the
    // Authoring chain (view-local rotation undone, wrapped u); points
    // with no base pixel (behind-camera rectilinear …) are skipped.
    if (event.tool === "seam" && event.seam) {
      const accumulator = createSeamStrokeAccumulator({
        imageId: event.seam.imageId,
        erase: event.seam.erase,
        radius: event.seam.radius,
      });
      const base = this.canvasPxToBasePx(event.x, event.y);
      if (base) accumulator.add(base[0], base[1]);
      this.gesture = { kind: "seamStroke", accumulator };
      this.requestFrame();
      return;
    }

    // 0. Color sampler: a click reports the pixel under the
    // cursor and never starts a drag. Runs before the crop handles so a
    // click inside the crop rect samples instead of moving it. The pick is
    // OUTPUT uv (dropper command space): the authoring chain (view-local
    // rotation undone, wrapped u) → base px → crop offset.
    if (event.tool === "sampler") {
      const baseUv = this.canvasPxToBaseUvWrapped(event.x, event.y);
      if (baseUv) {
        const view = this.scene.view;
        const baseX = baseUv[0] * view.baseW;
        const baseY = baseUv[1] * view.baseH;
        const crop = this.scene.cropRect;
        const outW = crop ? crop.width : view.baseW;
        const outH = crop ? crop.height : view.baseH;
        const offX = crop ? crop.x : 0;
        const offY = crop ? crop.y : 0;
        const clamp01 = (value: number) => Math.min(1, Math.max(0, value));
        const u = clamp01((baseX - offX) / Math.max(1, outW - 1));
        const v = clamp01((baseY - offY) / Math.max(1, outH - 1));
        this.callbacks.onSamplePick?.(u, v);
      }
      return;
    }

    // Canvas-edge drag rolls the view (view-local) unless a dedicated handle
    // or the center triangle takes the gesture first (owner spec item 2).
    const edgeRoll = () => {
      const canvas = this.canvas!;
      this.gesture = {
        kind: "viewRoll",
        center: [canvas.clientWidth / 2, canvas.clientHeight / 2],
        startAngle: Math.atan2(event.y - canvas.clientHeight / 2, event.x - canvas.clientWidth / 2),
        startRoll: this.viewModel.rollDeg,
      };
    };
    const edge = this.nearCanvasEdge(event.x, event.y);

    // 1. Crop handles (corner resize / inside move) — project state on commit.
    if (event.cropEditable && this.scene.cropRect) {
      const corner = this.cropHandleHit(event.x, event.y);
      if (corner) {
        this.startCropGesture(corner, event.x, event.y);
        return;
      }
      if (!edge && this.insideCropRect(event.x, event.y)) {
        this.startCropGesture("move", event.x, event.y);
        return;
      }
    }
    // 2. Rectilinear FoV edge boxes (project state on commit).
    if (event.cropEditable && this.fovHandleHit(event.x, event.y)) {
      this.startFovHandle(event.x);
      return;
    }
    // 3. The center crosshair triangle writes GLOBAL rotation on release
    // (it sits at the bottom edge, so it is tested before the edge-roll).
    if (this.centerTriangleHit(event.x, event.y)) {
      this.gesture = { kind: "centerTriangle", grabWorld: world };
      return;
    }
    // 4. Canvas-edge drag: view-local roll (never project state).
    if (edge) {
      edgeRoll();
      return;
    }
    if (event.tool === "select") {
      const hit = this.hitTestImage(event.x, event.y);
      if (hit) {
        this.gesture = { kind: "image", imageId: hit.id, lastWorld: world };
        this.callbacks.onSettledChange(this.settled());
        return;
      }
    }
    // 5. The roll tool drags into a GLOBAL roll delta (owner spec item 2:
    // "the roll tool writes global roll").
    if (event.tool === "roll") {
      this.gesture = { kind: "rollTool", lastX: event.x };
      return;
    }
    // Default: view-local pan (both axes, re-projection in every projection).
    const uv = this.canvasPxToBaseUv(event.x, event.y);
    this.gesture = { kind: "pan", grabUv: [uv[0], uv[1]], lastUv: [uv[0], uv[1]] };
  }

  onPointerMove(x: number, y: number): void {
    if (this.disposed) return;
    this.pointerEvents += 1;
    const gesture = this.gesture;
    if (!gesture) return;
    switch (gesture.kind) {
      case "pan": {
        const uv = this.canvasPxToBaseUv(x, y);
        // Keep the grabbed world bearing under the pointer: pan by the uv
        // delta (a true re-projection in every projection — the pan regression
        // test asserts rectilinear pan ≠ translation via the GPU path).
        this.viewModel.panU += gesture.grabUv[0] - uv[0];
        this.viewModel.panV += gesture.grabUv[1] - uv[1];
        this.viewModel.clampPan(this.wrapsU(), 0.5);
        this.requestFrame();
        break;
      }
      case "viewRoll": {
        const canvas = this.canvas!;
        const angle = Math.atan2(y - canvas.clientHeight / 2, x - canvas.clientWidth / 2);
        const delta = ((angle - gesture.startAngle) * 180) / Math.PI;
        this.viewModel.rollDeg = gesture.startRoll + delta;
        this.requestFrame();
        break;
      }
      case "image": {
        const world = this.canvasPxToWorld(x, y);
        if (!world) return;
        const delta = bearingDelta(gesture.lastWorld, world);
        gesture.lastWorld = world;
        if (delta) {
          // Live Scene mutation — instant re-warp, others stay put.
          applyLivePoseDelta(this.scene, gesture.imageId, delta[0], delta[1]);
          this.schedulePoseCommit(gesture.imageId);
          this.requestFrame();
        }
        break;
      }
      case "crop": {
        const uv = this.canvasPxToBaseUv(x, y);
        this.updateCropFromGesture(gesture, uv);
        this.requestFrame();
        break;
      }
      case "fovHandle": {
        // HFOV from the handle distance to the canvas center, normalized by
        // the starting distance (the handle starts at the canvas edge at the
        // current FoV — no jump at drag start, zoom-independent).
        const canvas = this.canvas!;
        const half = canvas.clientWidth / 2;
        const dist = Math.abs(x - half) / Math.max(1, half);
        const ratio = Math.min(8, Math.max(0.02, dist / Math.max(1e-3, gesture.startDist)));
        const hfov = Math.min(
          179,
          Math.max(
            1,
            2 * Math.atan(Math.tan((gesture.startHfov * Math.PI) / 360) * ratio) * (180 / Math.PI),
          ),
        );
        this.pendingRectHfov = hfov;
        this.requestFrame();
        break;
      }
      case "rollTool": {
        // The roll tool drags into a GLOBAL roll delta (committed on release).
        const deltaDeg = (x - gesture.lastX) * 0.25;
        gesture.lastX = x;
        if (deltaDeg !== 0) {
          this.pendingGlobalDelta[2] += deltaDeg;
          this.requestFrame();
        }
        break;
      }
      case "centerTriangle": {
        // The crosshair triangle writes GLOBAL rotation (project state).
        const world = this.canvasPxToWorld(x, y);
        if (!world) return;
        const delta = bearingDelta(gesture.grabWorld, world);
        if (delta) {
          gesture.grabWorld = world;
          this.pendingGlobalDelta[0] += delta[0];
          this.pendingGlobalDelta[1] += delta[1];
          this.requestFrame();
        }
        break;
      }
      case "seamStroke": {
        const base = this.canvasPxToBasePx(x, y);
        if (base) gesture.accumulator.add(base[0], base[1]);
        this.requestFrame();
        break;
      }
    }
  }

  onPointerUp(): void {
    if (this.disposed) return;
    const wasGesture = this.gesture?.kind;
    if (wasGesture === "seamStroke") {
      const stroke = (
        this.gesture as Extract<Gesture, { kind: "seamStroke" }>
      ).accumulator.stroke();
      this.gesture = null;
      if (stroke) this.callbacks.onSeamStrokeCommit?.(stroke);
      this.callbacks.onSettledChange(this.settled());
      this.scheduleSettle();
      return;
    }
    this.gesture = null;
    if (wasGesture === "crop" && this.pendingCrop !== undefined) {
      this.flushCropCommit();
    }
    if (wasGesture === "fovHandle" && this.pendingRectHfov !== null) {
      this.flushFovCommit();
    }
    if (wasGesture === "centerTriangle" || wasGesture === "rollTool") {
      this.flushGlobalRotation();
    }
    this.callbacks.onSettledChange(this.settled());
    this.scheduleSettle();
  }

  onDoubleClick(x: number, y: number, cropEditable = false): void {
    if (this.disposed) return;
    // Crop editing: double-click OUTSIDE the rect clears it (the
    // Crop rectangle toolbar title promises this).
    if (cropEditable && this.scene.cropRect) {
      const rect = this.scene.cropRect;
      const box = this.cropRectToCanvas(rect);
      const canvas = this.canvas!;
      if (box) {
        const px = x / canvas.clientWidth;
        const py = y / canvas.clientHeight;
        const inside = px >= box[0] && px <= box[2] && py >= box[1] && py <= box[3];
        if (!inside) {
          this.pendingCrop = null;
          this.scene.cropRect = null;
          this.callbacks.onCropCommit(null);
          return;
        }
      }
    }
    // Recenter: the clicked bearing becomes the view center (closed form).
    const world = this.canvasPxToWorld(x, y);
    if (!world) return;
    // The pick chain is world = (V·G)ᵀ·ray (canvasPxToWorld / shader), so the
    // recentered view must satisfy (V'·G)ᵀ·(0,0,1) = world, i.e.
    // V'ᵀ·(0,0,1) = G·world. Since R(yawPitchDegForWorldDir(d))ᵀ·(0,0,1) = d
    // by construction (the identity-G case), V' is exactly
    // R(yawPitchDegForWorldDir(G·world)): the yaw/pitch of the GLOBAL-rotated
    // clicked direction, with no Gᵀ term (the previous transpose-of-G form
    // solved the wrong premise (G·V)ᵀ·(0,0,1) = world and was only correct
    // for identity G).
    const viewLocal = mulMatVec(this.scene.view.globalRot, world);
    const [yaw, pitch] = yawPitchDegForWorldDir(viewLocal);
    const v = rotationMatrixFromYawPitchRollDeg(yaw, pitch, 0);
    const [vy, vp, vr] = yawPitchRollDegFromRotationMatrix(v as RotationMatrix3);
    this.viewModel.yawDeg = vy;
    this.viewModel.pitchDeg = vp;
    this.viewModel.rollDeg = vr;
    this.requestFrame();
  }

  onWheel(deltaZoom: number): void {
    if (this.disposed) return;
    this.setZoom(this.viewModel.zoom * deltaZoom);
  }

  setZoom(zoom: number): void {
    this.viewModel.zoom = Math.min(8, Math.max(0.25, zoom));
    this.requestFrame();
    this.callbacks.onSettledChange(this.settled());
  }

  resetView(): void {
    this.viewModel.reset();
    this.requestFrame();
    this.callbacks.onSettledChange(this.settled());
  }

  // ---- semantic tools ----

  /** Center-handle / straighten / roll-tool: queued global rotation deltas
   * (yaw, pitch, roll — project state, committed through editor_set_rotation). */
  private pendingGlobalDelta: [number, number, number] = [0, 0, 0];

  /** Apply a global-rotation delta immediately (straighten tool buttons). */
  queueGlobalRotationDelta(yawDeltaDeg: number, pitchDeltaDeg: number): void {
    this.pendingGlobalDelta[0] += yawDeltaDeg;
    this.pendingGlobalDelta[1] += pitchDeltaDeg;
    this.flushGlobalRotation();
  }

  private flushGlobalRotation(): void {
    const [dy, dp, dr] = this.pendingGlobalDelta;
    this.pendingGlobalDelta = [0, 0, 0];
    if (dy === 0 && dp === 0 && dr === 0) return;
    const editor = this.scene.view;
    // Current global rotation in Euler + the delta, then commit.
    const [gy, gp, gr] = yawPitchRollDegFromRotationMatrix(editor.globalRot as RotationMatrix3);
    this.callbacks.onGlobalRotationCommit(gy + dy, gp + dp, gr + dr);
  }

  private schedulePoseCommit(imageId: number): void {
    if (this.poseCommitTimer !== null) window.clearTimeout(this.poseCommitTimer);
    this.poseCommitTimer = window.setTimeout(() => {
      this.poseCommitTimer = null;
      const image = this.scene.getImage(imageId);
      if (!image) return;
      const [yaw, pitch, roll] = yawPitchRollDegFromRotationMatrix(
        image.rotWorldFromCam as RotationMatrix3,
      );
      this.callbacks.onPoseCommit(imageId, yaw, pitch, roll);
    }, POSE_COMMIT_DEBOUNCE_MS);
  }

  // ---- crop + fov handles ----

  pendingCrop: CropRect | null | undefined;
  pendingRectHfov: number | null = null;

  startCropGesture(handle: "move" | "tl" | "tr" | "bl" | "br", x: number, y: number): void {
    const crop = this.pendingCrop ?? this.currentCrop();
    if (!crop) return;
    const uv = this.canvasPxToBaseUv(x, y);
    this.gesture = {
      kind: "crop",
      handle,
      startRect: { ...crop },
      startUv: [uv[0], uv[1]],
      baseW: this.scene.view.baseW,
      baseH: this.scene.view.baseH,
    };
  }

  private currentCrop(): CropRect | null {
    // The Scene carries crop as offset only; the PE window owns the rect.
    return this.scene.cropRect ?? null;
  }

  private updateCropFromGesture(
    gesture: Extract<Gesture, { kind: "crop" }>,
    uv: [number, number],
  ): void {
    const dUv: [number, number] = [uv[0] - gesture.startUv[0], uv[1] - gesture.startUv[1]];
    const rect = { ...gesture.startRect };
    const dX = dUv[0] * gesture.baseW;
    const dY = dUv[1] * gesture.baseH;
    if (gesture.handle === "move") {
      rect.x = Math.round(rect.x + dX);
      rect.y = Math.round(rect.y + dY);
    } else {
      // Corner resize: move the grabbed corner, keep the opposite one fixed.
      if (gesture.handle === "tl" || gesture.handle === "bl") {
        rect.x = Math.round(rect.x + dX);
        rect.width = Math.max(16, Math.round(rect.width - dX));
      } else {
        rect.width = Math.max(16, Math.round(rect.width + dX));
      }
      if (gesture.handle === "tl" || gesture.handle === "tr") {
        rect.y = Math.round(rect.y + dY);
        rect.height = Math.max(16, Math.round(rect.height - dY));
      } else {
        rect.height = Math.max(16, Math.round(rect.height + dY));
      }
    }
    this.pendingCrop = rect;
    this.scene.cropRect = rect;
  }

  private flushCropCommit(): void {
    const rect = this.pendingCrop;
    this.pendingCrop = undefined;
    if (rect === undefined) return;
    this.callbacks.onCropCommit(rect);
  }

  startFovHandle(x: number): void {
    // Normalize by the starting distance so the drag begins exactly at the
    // current FoV (the handle starts at the canvas edge).
    const canvas = this.canvas!;
    const half = canvas.clientWidth / 2;
    const startDist = Math.max(1e-3, Math.abs(x - half) / Math.max(1, half));
    this.gesture = {
      kind: "fovHandle",
      startHfov: this.scene.view.rectilinearHfovDeg,
      startDist,
    };
  }

  private flushFovCommit(): void {
    const hfov = this.pendingRectHfov;
    this.pendingRectHfov = null;
    if (hfov === null) return;
    this.callbacks.onRectHfovCommit(hfov);
  }

  // ---- handle hit tests (canvas pixel space) ----

  private static readonly HANDLE_HIT_PX = 10;

  /** The crop rect's corner handles in canvas px: [x0,y0,x1,y1] box. */
  private cropHandleHit(x: number, y: number): "tl" | "tr" | "bl" | "br" | null {
    const rect = this.scene.cropRect;
    if (!rect) return null;
    const box = this.cropRectToCanvas(rect);
    if (!box) return null;
    const canvas = this.canvas!;
    const corners: Array<["tl" | "tr" | "bl" | "br", number, number]> = [
      ["tl", box[0], box[1]],
      ["tr", box[2], box[1]],
      ["bl", box[0], box[3]],
      ["br", box[2], box[3]],
    ];
    for (const [corner, hx, hy] of corners) {
      if (
        Math.abs(x - hx * canvas.clientWidth) <= PeEngine.HANDLE_HIT_PX &&
        Math.abs(y - hy * canvas.clientHeight) <= PeEngine.HANDLE_HIT_PX
      ) {
        return corner;
      }
    }
    return null;
  }

  /** Dragging inside the crop rect moves it (commit on release). */
  private insideCropRect(x: number, y: number): boolean {
    const rect = this.scene.cropRect;
    if (!rect) return false;
    const box = this.cropRectToCanvas(rect);
    if (!box) return false;
    const canvas = this.canvas!;
    const px = x / canvas.clientWidth;
    const py = y / canvas.clientHeight;
    return px > box[0] && px < box[2] && py > box[1] && py < box[3];
  }

  /** Rectilinear FoV boxes sit at the mid-height canvas edges. */
  private fovHandleHit(x: number, y: number): boolean {
    if ((this.scene.view.projection as string) !== "rectilinear") return false;
    const canvas = this.canvas!;
    const half = canvas.clientHeight / 2;
    if (Math.abs(y - half) > 16) return false;
    return x <= 14 || x >= canvas.clientWidth - 14;
  }

  /** The crosshair triangle handle below the canvas center. */
  private centerTriangleHit(x: number, y: number): boolean {
    const canvas = this.canvas!;
    const cx = canvas.clientWidth / 2;
    const ty = canvas.clientHeight - 8;
    return Math.abs(x - cx) <= 10 && y >= ty - 10 && y <= ty + 2;
  }

  /** Canvas-edge zone for the view-local roll drag. */
  private nearCanvasEdge(x: number, y: number): boolean {
    const canvas = this.canvas!;
    const m = 16;
    return x <= m || y <= m || x >= canvas.clientWidth - m || y >= canvas.clientHeight - m;
  }

  /** Per-image hit test (pointer → bearing → image, topmost wins). */
  hitTestImage(x: number, y: number): SceneImage | null {
    const world = this.canvasPxToWorld(x, y);
    if (!world) return null;
    const drawable = [...this.scene.drawable()].sort((a, b) => b.order - a.order);
    for (const image of drawable) {
      const px = projectWorldDirToPixel({
        rotWorldFromCam: image.rotWorldFromCam,
        intrinsics: image.intrinsics,
        imgW: image.imgW,
        imgH: image.imgH,
        wdir: world,
        translation: image.translation,
        planeAxis: image.planeAxis,
      });
      if (px) return image;
    }
    return null;
  }

  /** Test seam (R-3): force the image-drag gesture onto a specific image,
   * bypassing the geometry hit test (jsdom has no real canvas size). */
  gestureImageDragForTest(imageId: number): void {
    const world = this.canvasPxToWorld(50, 50) ?? [0, 0, 1];
    this.gesture = { kind: "image", imageId, lastWorld: world };
  }

  /** Settle path (§8): one engine frame cross-dissolves over the live render. */
  private scheduleSettle(): void {
    if (this.settleTimer !== null) window.clearTimeout(this.settleTimer);
    this.settleTimer = window.setTimeout(() => {
      this.settleTimer = null;
      if (!this.disposed) this.callbacks.onSettleFrame();
    }, SETTLE_DEBOUNCE_MS);
  }

  private requestFrame(): void {
    // Any live-frame request invalidates the frozen settle overlay: the live
    // render takes over until the next settle (design §8 cross-dissolve).
    this.callbacks.onLiveFrame();
    this.renderer?.requestFrame();
  }

  dispose(): void {
    this.disposed = true;
    for (const timer of [this.poseCommitTimer, this.settleTimer]) {
      if (timer !== null) window.clearTimeout(timer);
    }
    this.renderer?.dispose();
    this.textures?.dispose();
    this.renderer = null;
    this.textures = null;
    this.canvas = null;
  }
}

export type PeTool = "select" | "pan" | "roll" | "mask" | "annotate" | "sampler" | "seam";

/** Shortest-arc bearing delta as (yawDeg, pitchDeg) — the per-image drag math. */
function bearingDelta(from: Vec3, to: Vec3): [number, number] | null {
  const nf = Math.hypot(from[0], from[1], from[2]);
  const nt = Math.hypot(to[0], to[1], to[2]);
  if (nf <= 0 || nt <= 0) return null;
  const dot = (from[0] * to[0] + from[1] * to[1] + from[2] * to[2]) / (nf * nt);
  const angle = Math.acos(Math.min(1, Math.max(-1, dot)));
  if (angle < 1e-9) return [0, 0];
  // Decompose the rotation about the from×to axis into yaw/pitch deltas via
  // the closed-form decomposition of the delta direction
  // ("bearing delta → image yaw/pitch delta").
  const [yaw, pitch] = yawPitchDegForWorldDir(to);
  const [yaw0, pitch0] = yawPitchDegForWorldDir(from);
  let dy = yaw - yaw0;
  if (dy > 180) dy -= 360;
  if (dy < -180) dy += 360;
  const dp = pitch - pitch0;
  // Guard the gimbal neighborhood: if the decomposition collapses, fall back
  // to the raw arc scaled onto yaw (rare in practice for drags).
  if (Math.abs(dy) + Math.abs(dp) < 1e-9 && angle > 1e-6) {
    return [(angle * 180) / Math.PI, 0];
  }
  return [dy, dp];
}

function transposeMulVec(m: number[][], v: Vec3): Vec3 {
  return [
    m[0][0] * v[0] + m[1][0] * v[1] + m[2][0] * v[2],
    m[0][1] * v[0] + m[1][1] * v[1] + m[2][1] * v[2],
    m[0][2] * v[0] + m[1][2] * v[1] + m[2][2] * v[2],
  ];
}

export { imageCenterWorld };
