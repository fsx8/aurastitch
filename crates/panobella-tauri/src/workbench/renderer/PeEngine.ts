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
import { dragCrop, type CropHandle } from "../picture/stage/cropDrag";
import { photoBounds, turnTo } from "../picture/stage/scenery";
import {
  WHOLE_BASE,
  cropWithSurroundings,
  fitRect,
  mixFits,
  sameFit,
  type Insets,
  type StageFit,
} from "../picture/stage/viewport";
import { Renderer, imageCenterWorld, worldToStage } from "./core/Renderer";
import { Scene, type DisplayMode, type SceneImage, type SceneView } from "./core/Scene";
import { ViewModel } from "./core/ViewModel";
import type { WebGL2 } from "./gl/backend";
import {
  applyLivePoseDelta,
  applyProjectToScene,
  imageSizeRegistry,
  whiteLevel,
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
import { mulMat } from "./math/rotation";
import { TextureCache } from "./textures";

export type PeEngineCallbacks = {
  /** Debounced per-image pose commit (yaw/pitch/roll degrees). */
  onPoseCommit: (imageId: number, yawDeg: number, pitchDeg: number, rollDeg: number) => void;
  /** Debounced global rotation commit (straighten/center tools). */
  onGlobalRotationCommit: (
    yawDeg: number,
    pitchDeg: number,
    rollDeg: number,
  ) => Promise<void> | void;
  /** Debounced crop rect commit (base coordinates). */
  onCropCommit: (
    rect: { x: number; y: number; width: number; height: number } | null,
  ) => Promise<void> | void;
  /** Rectilinear FoV commit (edge handles). */
  onRectHfovCommit: (hfovDeg: number) => void;
  /** Color sampler pick: output uv at the click, crop-adjusted
   * — the same coordinate space the WB/HDR dropper commands take. */
  onSamplePick?: (u: number, v: number) => void;
  /** Seam-tool stroke commit (ADR-0032): ONE callback per pointer
   * stroke (drag) — stroke-level undo coalescing happens backend-side. */
  onSeamStrokeCommit?: (stroke: SeamStroke) => void;
  /** Photos tool: a click on the photo `id`, or beside all photos. */
  onPhotoPick?: (id: number | null, add: boolean) => void;
  /** Photos tool: the photos have new places, in one step. */
  onPhotosMoved?: (poses: PhotoPose[]) => Promise<void> | void;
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
      handle: CropHandle;
      startRect: CropRect;
      startUv: [number, number];
      baseW: number;
      baseH: number;
    }
  | { kind: "fovHandle"; startHfov: number; startDist: number }
  | { kind: "centerTriangle"; grabWorld: Vec3 }
  | { kind: "rollTool"; lastX: number }
  | { kind: "turn"; grabWorld: Vec3 }
  | { kind: "frameRoll"; startAngle: number; startRoll: number }
  /** Photos: pressed, not moved yet. */
  | { kind: "press"; at: [number, number]; photo: number | null; held: number | null; add: boolean }
  | { kind: "photos"; grabbed: number; grab: Vec3; start: Map<number, PhotoAngles> }
  | { kind: "seamStroke"; accumulator: SeamStrokeAccumulator };

/** Yaw, pitch and roll of a photo, degrees. */
export type PhotoAngles = [number, number, number];
export type PhotoPose = { id: number; angles: PhotoAngles };

export type CropRect = { x: number; y: number; width: number; height: number };

/** What the fitted stage shows; without it the whole base canvas fills the
 * element, as the Panorama Editor does. */
export type StageFraming = { show: "crop" | "surroundings"; insets: Insets };

/** Values shown before the project has them: during a gesture and until the
 * answer of its command arrives. */
export type LiveView = {
  /** Yaw, pitch and roll of the panorama, degrees. */
  rotation?: [number, number, number];
  crop?: CropRect | null;
  hfovDeg?: number;
  compression?: Partial<SceneView["settings"]>;
  photos?: ReadonlyMap<number, PhotoAngles>;
  /** Brightness per photo and channel, for all photos. */
  gains?: ReadonlyMap<number, SceneImage["gainRgb"]>;
};

const POSE_COMMIT_DEBOUNCE_MS = 400;
const SETTLE_DEBOUNCE_MS = 550;
/** On the fitted stage (`setFraming`). */
const STAGE_SETTLE_MS = 400;
const FIT_MOVE_MS = 150;
/** A press that moves less than this is a click. */
const CLICK_PX = 4;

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
  private framing: StageFraming | null = null;
  /** The fit being moved to, and the size and region it was made for. */
  private fitTarget: StageFit | null = null;
  private fitMove: { from: StageFit; startedAt: number } | null = null;
  private fitSize: [number, number] = [0, 0];
  private surroundings: { key: string; rect: CropRect } | null = null;
  private live: LiveView | null = null;
  private liveListeners = new Set<() => void>();
  /** What decides where every pixel of the picture lies, as of the last sync. */
  private geometry = "";
  private lastSync: Parameters<PeEngine["syncProject"]> | null = null;
  /** The crop keeps this width / height while it is resized. */
  cropAspect: number | null = null;
  private fitHeld = false;
  private cropForTurn: (() => CropRect | null) | null = null;
  /** Space is held: every drag moves the view. */
  panHeld = false;
  /** Photos: a drag moves these. */
  private selectedPhotos: ReadonlySet<number> = new Set();
  private hovered: number | null = null;
  /** Stored gains the engine has not solved the rest of the picture with yet. */
  private keptGains: { gains: NonNullable<LiveView["gains"]>; key: string } | null = null;
  /** Instrumentation for the R-2 "no React state on the pointer path" test. */
  pointerEvents = 0;

  constructor(private callbacks: PeEngineCallbacks) {}

  // ---- fitted stage ----

  /** Shows the crop, or the crop and its surroundings, in true proportions. */
  setFraming(framing: StageFraming | null): void {
    this.framing = framing;
    if (!framing) {
      this.viewModel.fit = WHOLE_BASE;
      this.fitTarget = null;
    }
    this.renderer?.requestFrame();
  }

  /** The visible crop: the live one, or the whole canvas without a crop. */
  get cropOrCanvas(): CropRect {
    const { baseW, baseH } = this.scene.view;
    return this.scene.cropRect ?? { x: 0, y: 0, width: baseW, height: baseH };
  }

  /** Brings the fit up to date with stage size, crop and framing. Runs before
   * every frame, so a resized window never shows a stretched picture. */
  updateFit(): void {
    const canvas = this.canvas;
    if (!canvas || !this.framing) return;
    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    if (width <= 0 || height <= 0) return;
    const resized = width !== this.fitSize[0] || height !== this.fitSize[1];
    this.fitSize = [width, height];
    // The picture must not move under a gesture that edits it.
    const held =
      (this.fitHeld || (this.gesture !== null && this.gesture.kind !== "pan")) && !resized;
    if (!held || !this.fitTarget) {
      const { baseW, baseH } = this.scene.view;
      const target = fitRect(
        { width, height },
        { width: baseW, height: baseH },
        this.framing.show === "crop" ? this.cropOrCanvas : this.cropSurroundings(),
        this.framing.insets,
      );
      if (!this.fitTarget || resized) {
        this.viewModel.fit = target;
        this.fitMove = null;
      } else if (!sameFit(target, this.fitTarget)) {
        this.fitMove = { from: this.viewModel.fit, startedAt: performance.now() };
      }
      this.fitTarget = target;
    }
    if (this.fitMove && this.fitTarget) {
      const t = prefersReducedMotion()
        ? 1
        : Math.min(1, (performance.now() - this.fitMove.startedAt) / FIT_MOVE_MS);
      // Ease out: quick start, soft stop.
      this.viewModel.fit =
        t >= 1 ? this.fitTarget : mixFits(this.fitMove.from, this.fitTarget, 1 - (1 - t) * (1 - t));
      if (t >= 1) this.fitMove = null;
      else this.renderer?.requestFrame();
    }
  }

  /** The region around the crop. It stays as it is while the crop moves inside
   * it, so the picture does not jump after every small edit. */
  private cropSurroundings(): CropRect {
    const crop = this.cropOrCanvas;
    const view = this.scene.view;
    const key = JSON.stringify([
      view.projection,
      view.settings,
      view.baseW,
      view.baseH,
      view.rectilinearHfovDeg,
      this.scene.drawable().map((image) => image.id),
    ]);
    const last = this.surroundings;
    if (last?.key === key) {
      const r = last.rect;
      const inside =
        crop.x >= r.x - 1 &&
        crop.y >= r.y - 1 &&
        crop.x + crop.width <= r.x + r.width + 1 &&
        crop.y + crop.height <= r.y + r.height + 1;
      if (inside && Math.max(crop.width / r.width, crop.height / r.height) > 0.45) return r;
    }
    const rect = cropWithSurroundings(crop, photoBounds(this.scene), {
      width: view.baseW,
      height: view.baseH,
    });
    this.surroundings = { key, rect };
    return rect;
  }

  /** The picture stays where it is while its values change under the hand. */
  holdFit(held: boolean): void {
    this.fitHeld = held;
    if (!held) this.renderer?.requestFrame();
  }

  /** A gesture or a slider is changing the picture. */
  get busy(): boolean {
    return this.fitHeld || this.gesture !== null;
  }

  setCropAspect(aspect: number | null): void {
    this.cropAspect = aspect;
  }

  /** Gives the crop that belongs to the view as it is turned now, or null to
   * leave the crop alone. Runs with every live turn, so it has to be quick. */
  setCropForTurn(cropFor: (() => CropRect | null) | null): void {
    this.cropForTurn = cropFor;
  }

  // ---- live values ----

  /** Called whenever a live value changes, outside React. */
  subscribeLive(listener: () => void): () => void {
    this.liveListeners.add(listener);
    return () => this.liveListeners.delete(listener);
  }

  /** The values on the stage now, live ones included. */
  currentView(): { rotation: [number, number, number]; crop: CropRect; hfovDeg: number } {
    const editor = this.lastSync?.[0]?.project.editor;
    return {
      rotation: this.live?.rotation ?? [
        editor?.global_yaw_deg ?? 0,
        editor?.global_pitch_deg ?? 0,
        editor?.global_roll_deg ?? 0,
      ],
      crop: this.cropOrCanvas,
      hfovDeg: this.scene.view.rectilinearHfovDeg,
    };
  }

  selectPhotos(ids: ReadonlySet<number>): void {
    this.selectedPhotos = ids;
    this.renderer?.requestFrame();
  }

  /** The photo under the pointer, or named by a control elsewhere. */
  get hoveredPhoto(): number | null {
    return this.hovered;
  }

  hoverPhoto(id: number | null): void {
    if (this.hovered === id) return;
    this.hovered = id;
    this.renderer?.requestFrame();
  }

  /** Where a photo looks now, live values included. */
  photoAngles(id: number): PhotoAngles | null {
    const live = this.live?.photos?.get(id);
    if (live) return live;
    const image = this.scene.getImage(id);
    return image
      ? yawPitchRollDegFromRotationMatrix(image.rotWorldFromCam as RotationMatrix3)
      : null;
  }

  /** The brightness the engine found for a photo, without live values. */
  storedGain(id: number): SceneImage["gainRgb"] | null {
    return this.keptGains?.gains.get(id) ?? this.lastSync?.[1]?.gains?.[String(id)] ?? null;
  }

  /** Moves photos by keyboard: shares of the visible picture. */
  nudgePhotos(ids: Iterable<number>, du: number, dv: number): void {
    const { canvas } = this;
    const list = [...ids];
    const first = this.scene.getImage(list[0]);
    if (!canvas || !first) return;
    const w = canvas.clientWidth;
    const h = canvas.clientHeight;
    const center = imageCenterWorld(first);
    const at = this.worldToCanvasRaw(center);
    if (!at) return;
    const step = Math.max(w, h);
    const to = this.canvasPxToWorld(at[0] * w + du * step - 0.5, at[1] * h + dv * step - 0.5);
    if (!to) return;
    const start = this.anglesOf(list);
    this.setLive({ photos: movedPhotos(start, list[0], center, to) });
  }

  /** Stores the photos where the stage shows them. */
  commitPhotos(): void {
    const { photos } = this.live ?? {};
    if (!photos) return;
    const poses = [...photos].map(([id, angles]) => ({ id, angles }));
    void this.commitLive(() => this.callbacks.onPhotosMoved?.(poses));
  }

  private anglesOf(ids: Iterable<number>): Map<number, PhotoAngles> {
    const angles = new Map<number, PhotoAngles>();
    for (const id of ids) {
      const now = this.scene.getImage(id)?.enabled ? this.photoAngles(id) : null;
      if (now) angles.set(id, now);
    }
    return angles;
  }

  /** Shows values the project does not have yet; `null` takes them back. */
  setLive(patch: LiveView | null): void {
    if (!patch || patch.gains) this.keptGains = null;
    this.live = patch ? { ...this.live, ...patch } : null;
    if (patch) this.applyLive();
    if (patch?.rotation && patch.crop === undefined) {
      const crop = this.cropForTurn?.();
      if (crop) {
        this.live = { ...this.live, crop };
        this.applyLive();
      }
    }
    if (patch) {
      // Shown below.
    } else if (this.lastSync) this.syncProject(...this.lastSync);
    // A new crop shows other parts of the same picture: the engine frame stays
    // where it is. Everything else moves the picture itself.
    const onlyCrop = patch !== null && Object.keys(patch).every((key) => key === "crop");
    if (onlyCrop) this.requestViewFrame();
    else this.requestFrame();
    this.scheduleSettle();
    for (const listener of this.liveListeners) listener();
  }

  private applyLive(): void {
    const gains = this.live?.gains ?? this.keptGains?.gains;
    if (gains) {
      for (const image of this.scene.images) {
        image.gainRgb = gains.get(image.id) ?? image.gainRgb;
      }
      const white = whiteLevel(this.scene.images);
      for (const image of this.scene.images) image.whiteRgb = white;
    }
    const live = this.live;
    if (!live) return;
    for (const [id, angles] of live.photos ?? []) {
      const image = this.scene.getImage(id);
      if (image) image.rotWorldFromCam = rotationMatrixFromYawPitchRollDeg(...angles);
    }
    const view = this.scene.view;
    if (live.rotation) view.globalRot = rotationMatrixFromYawPitchRollDeg(...live.rotation);
    if (live.crop !== undefined) this.scene.cropRect = live.crop;
    if (live.hfovDeg !== undefined) view.rectilinearHfovDeg = live.hfovDeg;
    if (live.compression) view.settings = { ...view.settings, ...live.compression };
  }

  /** Runs the command that makes the live values real. They stay on the stage
   * until its answer is there, and go away if it failed. */
  async commitLive(run: () => Promise<unknown> | unknown): Promise<void> {
    const committed = this.live;
    const before = this.lastSync?.[0] ?? null;
    try {
      await run();
    } finally {
      // The new project state reaches the engine with the next React commit.
      window.setTimeout(() => {
        const unchanged = (this.lastSync?.[0] ?? null) === before;
        if (!this.disposed && unchanged && this.live === committed && !this.gesture) {
          this.setLive(null);
        }
      }, 120);
    }
  }

  get textureCache(): TextureCache | null {
    return this.textures;
  }

  /** Takes over the full size of a photo. Its texture brings it; without the
   * live renderer something else has to. */
  readonly learnSize = (imageId: number, width: number, height: number): void => {
    const known = imageSizeRegistry.get(imageId);
    imageSizeRegistry.set(imageId, [width, height]);
    const image = this.scene.getImage(imageId);
    if (!image || (known && image.imgW === width && image.imgH === height)) return;
    image.imgW = width;
    image.imgH = height;
    if (this.renderer) this.renderer.requestFrame();
    else this.requestFrame();
  };

  /** The sizes of all photos on the stage are known, not assumed. */
  get sizesKnown(): boolean {
    return this.scene.drawable().every((image) => imageSizeRegistry.has(image.id));
  }

  attach(canvas: HTMLCanvasElement, gl: WebGL2 | null): void {
    this.canvas = canvas;
    if (gl) {
      this.textures = new TextureCache(gl, undefined, undefined, this.learnSize);
      this.renderer = new Renderer(canvas, this.scene, this.viewModel, this.textures);
      this.renderer.onBeforeDraw = () => this.updateFit();
      this.renderer.onContextLost = () => {
        this.callbacks.onSettledChange(this.settled());
        this.callbacks.onContextLost();
      };
      this.renderer.onContextRestored = () => {
        // The old texture handles belong to the lost context: drop them so
        // the lazy loader re-uploads from the cached sources (a restore that
        // leaves stale handles can never actually resume live rendering).
        this.textures?.dispose();
        this.textures = new TextureCache(gl, undefined, undefined, this.learnSize);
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
      if (this.textures.has(image.id)) continue;
      const redraw = () => this.renderer?.requestFrame();
      void this.textures
        .ensure({
          imageId: image.id,
          maxDimension: 2048,
          firstDimension: this.framing ? 512 : undefined,
          onReplaced: redraw,
        })
        .then((texture) => {
          if (texture) redraw();
        });
    }
  }

  syncProject(
    projectState: ProjectStateResponse | null,
    extras: RenderExtras | null,
    hiddenImageIds: Set<number> | null,
  ): void {
    if (!projectState) return;
    const newProject = this.lastSync?.[0]?.project !== projectState.project;
    const newGains = extras?.gains != null && extras !== this.lastSync?.[1];
    this.lastSync = [projectState, extras, hiddenImageIds];
    this.forgetReplacedPhotos(projectState);
    applyProjectToScene(this.scene, projectState.project, extras, hiddenImageIds);
    const light = lightKey(projectState);
    if (newGains || (this.keptGains && this.keptGains.key !== light)) this.keptGains = null;
    if (newProject && !this.gesture) {
      if (this.live?.gains && !newGains) this.keptGains = { gains: this.live.gains, key: light };
      this.live = null;
    }
    this.applyLive();
    if (newProject || newGains) for (const listener of this.liveListeners) listener();
    this.primeTextures();
    if (this.framing && newProject) {
      const geometry = geometryKey(projectState);
      if (geometry !== this.geometry) this.callbacks.onLiveFrame();
      this.geometry = geometry;
      this.scheduleSettle();
    }
    this.renderer?.requestFrame();
  }

  /** Photo ids are positions in the list. After a photo was moved, added or
   * taken out, an id can mean another file, whose texture is a different one. */
  private forgetReplacedPhotos(projectState: ProjectStateResponse): void {
    const paths = new Map(projectState.project.images.map((image) => [image.id, image.image.path]));
    for (const [id, path] of this.photoPaths) {
      if (paths.get(id) === path) continue;
      this.textures?.forget(id);
      imageSizeRegistry.delete(id);
    }
    this.photoPaths = paths;
  }
  private photoPaths = new Map<number, string>();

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
    if (!this.viewModel.isRotated) {
      // The crop is a rectangle of the base canvas, so it needs no detour
      // through ray space, which loses corners that no ray reaches.
      const [u0, v0] = this.viewModel.baseToStageUv(rect.x / view.baseW, rect.y / view.baseH);
      const [u1, v1] = this.viewModel.baseToStageUv(
        (rect.x + rect.width) / view.baseW,
        (rect.y + rect.height) / view.baseH,
      );
      return u1 < 0 || u0 > 1 || v1 < 0 || v0 > 1 ? null : [u0, v0, u1, v1];
    }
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
    return worldToStage(this.scene, this.viewModel, world);
  }

  private worldToCanvasImpl(world: Vec3, wrapU: boolean): [number, number] | null {
    const raw = this.worldToCanvasRaw(world);
    if (!raw) return null;
    const v = raw[1];
    const u = wrapU && this.wrapsStage() ? this.viewModel.wrapStageU(raw[0]) : raw[0];
    if (u < -0.02 || u > 1.02 || v < -0.02 || v > 1.02) return null;
    return [u, v];
  }

  /** Whether the canvas repeats beside itself on the stage. */
  private wrapsStage(): boolean {
    return this.viewModel.fit.repeats && this.wrapsU();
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
    return this.viewModel.stageToBaseUv(u, v);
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
  canvasPxToBasePx(x: number, y: number): [number, number] | null {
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
    if (!this.viewModel.isRotated) {
      const [u0, v0] = this.viewModel.baseToStageUv(0, 0);
      const a = (this.viewModel.scaleU * canvas.clientWidth) / view.baseW;
      const d = (this.viewModel.scaleV * canvas.clientHeight) / view.baseH;
      return [a, 0, 0, d, u0 * canvas.clientWidth, v0 * canvas.clientHeight];
    }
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
    if (!this.wrapsStage()) return [[0, 0]];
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
    const ray = this.canvasPxToRay(x, y);
    if (!ray) return null;
    const composite = mulMat(this.viewModel.viewRotationMatrix(), this.scene.view.globalRot);
    return transposeMulVec(composite, ray);
  }

  /** Canvas pixel → ray of the canvas, before any rotation. */
  private canvasPxToRay(x: number, y: number): Vec3 | null {
    const view = this.scene.view;
    const [bu, bv] = this.canvasPxToBaseUv(x, y);
    const buEff = this.wrapsU() ? ((bu % 1) + 1) % 1 : bu;
    return worldDirForBaseOutput(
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
    /** Seam-tool state (ADR-0032): present only while the guard
     * allows painting (the window computes it; the engine stays pure). */
    seam?: { imageId: number; erase: boolean; radius: number };
  }): void {
    if (this.disposed) return;
    this.pointerEvents += 1;
    const world = this.canvasPxToWorld(event.x, event.y);
    if (event.tool === "frame" || event.tool === "look" || event.tool === "photos") {
      this.onStagePointerDown(
        event.button,
        event.x,
        event.y,
        event.tool,
        world,
        event.shift,
        Boolean(event.cropEditable),
      );
      return;
    }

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

    // 0b. Seam tool (ADR-0032): the whole canvas is the paint surface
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

  /** The fitted stage: Space, the middle or the right button moves the view.
   * In Frame the crop answers first and the picture around it turns. In Photos
   * a click selects, and a drag on a selected photo moves the selected ones. */
  private onStagePointerDown(
    button: number,
    x: number,
    y: number,
    tool: "frame" | "look" | "photos",
    world: Vec3 | null,
    add: boolean,
    cropEditable = false,
  ): void {
    if (tool === "photos" && button === 0 && !this.panHeld) {
      const photo = this.photoAt(x, y)?.id ?? null;
      const held = this.photoAt(x, y, this.selectedPhotos)?.id ?? null;
      this.gesture = { kind: "press", at: [x, y], photo, held, add };
      return;
    }
    if (tool === "frame" && !this.panHeld && (button === 2 || (button === 0 && add))) {
      const canvas = this.canvas;
      if (!canvas) return;
      const startAngle = Math.atan2(y - canvas.clientHeight / 2, x - canvas.clientWidth / 2);
      this.gesture = { kind: "frameRoll", startAngle, startRoll: this.currentView().rotation[2] };
      this.callbacks.onSettledChange(this.settled());
      return;
    }
    const pan = this.panHeld || button !== 0 || tool === "look";
    const handle = pan || !cropEditable ? null : this.cropHandleAt(x, y);
    if (handle) {
      // Without a crop the frame around the whole canvas is the crop.
      this.scene.cropRect = { ...this.cropOrCanvas };
      this.startCropGesture(handle, x, y);
    } else if (!pan) {
      if (!world) return;
      this.gesture = { kind: "turn", grabWorld: world };
    } else {
      const uv = this.canvasPxToBaseUv(x, y);
      this.gesture = { kind: "pan", grabUv: [uv[0], uv[1]], lastUv: [uv[0], uv[1]] };
    }
    this.callbacks.onSettledChange(this.settled());
  }

  /** What a drag at this place would do to the crop; null outside of it. */
  cropHandleAt(x: number, y: number): CropHandle | null {
    const canvas = this.canvas;
    const box = this.cropRectToCanvas(this.cropOrCanvas);
    if (!canvas || !box) return null;
    const left = box[0] * canvas.clientWidth;
    const right = box[2] * canvas.clientWidth;
    const top = box[1] * canvas.clientHeight;
    const bottom = box[3] * canvas.clientHeight;
    const grab = 10;
    if (x < left - grab || x > right + grab || y < top - grab || y > bottom + grab) return null;
    // A tiny crop keeps a middle that can be moved.
    const reachX = Math.min(grab, (right - left) / 4);
    const reachY = Math.min(grab, (bottom - top) / 4);
    const nearLeft = x <= left + reachX;
    const nearRight = x >= right - reachX;
    const nearTop = y <= top + reachY;
    const nearBottom = y >= bottom - reachY;
    // Corners reach further along the edges than the edges are thick.
    const corner = 18;
    const cornerX = Math.min(corner, (right - left) / 4);
    const cornerY = Math.min(corner, (bottom - top) / 4);
    const horizontal = nearTop || nearBottom;
    const vertical = nearLeft || nearRight;
    const l = nearLeft || (horizontal && x <= left + cornerX);
    const r = nearRight || (horizontal && x >= right - cornerX);
    const t = nearTop || (vertical && y <= top + cornerY);
    const b = nearBottom || (vertical && y >= bottom - cornerY);
    if (t && l) return "tl";
    if (t && r) return "tr";
    if (b && l) return "bl";
    if (b && r) return "br";
    if (t) return "t";
    if (b) return "b";
    if (l) return "l";
    if (r) return "r";
    return "move";
  }

  /** What the pointer should look like here: a crop handle, "turn", "pan" or
   * "panning". */
  cursorAt(x: number, y: number, tool: PeTool, cropEditable = false): string {
    const gesture = this.gesture;
    if (gesture?.kind === "photos") return "move";
    if (gesture?.kind === "crop") return gesture.handle;
    if (gesture?.kind === "turn" || gesture?.kind === "frameRoll") return "turning";
    if (gesture?.kind === "pan") return "panning";
    if (tool === "photos" && !this.panHeld) {
      if (this.photoAt(x, y, this.selectedPhotos)) return "move";
      return this.hovered === null ? "pan" : "pick";
    }
    if (this.panHeld || tool !== "frame") return "pan";
    return (cropEditable ? this.cropHandleAt(x, y) : null) ?? "turn";
  }

  /** Moves a crop edge by shares of the visible picture (keyboard). */
  nudgeCrop(handle: CropHandle, du: number, dv: number): CropRect {
    const canvas = this.canvas;
    const { baseW, baseH } = this.scene.view;
    const w = canvas?.clientWidth || 1;
    const h = canvas?.clientHeight || 1;
    // The same length on both axes: a share of the longer side.
    const step = Math.max(w, h);
    const crop = dragCrop(
      this.cropOrCanvas,
      handle,
      ((du * step) / w / this.viewModel.scaleU) * baseW,
      ((dv * step) / h / this.viewModel.scaleV) * baseH,
      { width: baseW, height: baseH },
      this.cropAspect,
    );
    this.setLive({ crop });
    return crop;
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
        this.requestViewFrame();
        break;
      }
      case "turn": {
        const ray = this.canvasPxToRay(x, y);
        if (!ray) return;
        const [, pitch, roll] = this.currentView().rotation;
        const [yaw, newPitch] = turnTo(gesture.grabWorld, ray, roll, pitch);
        this.setLive({ rotation: [yaw, newPitch, roll] });
        break;
      }
      case "frameRoll": {
        const canvas = this.canvas;
        if (!canvas) return;
        const angle = Math.atan2(y - canvas.clientHeight / 2, x - canvas.clientWidth / 2);
        let delta = ((angle - gesture.startAngle) * 180) / Math.PI;
        if (delta > 180) delta -= 360;
        if (delta < -180) delta += 360;
        const [yaw, pitch] = this.currentView().rotation;
        let nextRoll = gesture.startRoll + delta;
        if (nextRoll > 180) nextRoll -= 360;
        if (nextRoll < -180) nextRoll += 360;
        this.setLive({ rotation: [yaw, pitch, nextRoll] });
        break;
      }
      case "press": {
        const [x0, y0] = gesture.at;
        if (Math.hypot(x - x0, y - y0) < CLICK_PX) return;
        const grab = this.canvasPxToWorld(x0, y0);
        if (gesture.held !== null && grab) {
          const start = this.anglesOf(this.selectedPhotos);
          this.gesture = { kind: "photos", grabbed: gesture.held, grab, start };
        } else {
          const uv = this.canvasPxToBaseUv(x0, y0);
          this.gesture = { kind: "pan", grabUv: [uv[0], uv[1]], lastUv: [uv[0], uv[1]] };
        }
        this.onPointerMove(x, y);
        break;
      }
      case "photos": {
        const world = this.canvasPxToWorld(x, y);
        if (!world) return;
        this.setLive({
          photos: movedPhotos(gesture.start, gesture.grabbed, gesture.grab, world),
        });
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
        if (this.framing) this.setLive({ crop: this.scene.cropRect });
        else this.requestFrame();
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
    if (this.gesture?.kind === "press") {
      const { photo, add } = this.gesture;
      this.gesture = null;
      this.callbacks.onPhotoPick?.(photo, add);
      return;
    }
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
      if (this.framing) void this.commitLive(() => this.flushCropCommit());
      else void this.flushCropCommit();
    }
    if (wasGesture === "photos") this.commitPhotos();
    if ((wasGesture === "turn" || wasGesture === "frameRoll") && this.live?.rotation) {
      const rotation = this.live.rotation;
      void this.commitLive(() => this.callbacks.onGlobalRotationCommit(...rotation));
    }
    if (wasGesture === "fovHandle" && this.pendingRectHfov !== null) {
      this.flushFovCommit();
    }
    if (wasGesture === "centerTriangle" || wasGesture === "rollTool") {
      this.flushGlobalRotation();
    }
    this.callbacks.onSettledChange(this.settled());
    if (!this.framing) this.scheduleSettle();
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
          void this.callbacks.onCropCommit(null);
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

  /** Zoom by `factor` with the place under the pointer kept where it is. */
  zoomAt(x: number, y: number, factor: number): void {
    if (this.disposed) return;
    const before = this.canvasPxToBaseUv(x, y);
    // Out to the fitted view and no further: there is nothing beyond it.
    this.viewModel.zoom = Math.min(16, Math.max(1, this.viewModel.zoom * factor));
    if (this.viewModel.zoom === 1) {
      this.viewModel.panU = 0;
      this.viewModel.panV = 0;
    } else {
      const after = this.canvasPxToBaseUv(x, y);
      this.viewModel.panU += before[0] - after[0];
      this.viewModel.panV += before[1] - after[1];
      this.viewModel.clampPan(this.wrapsU(), 0.5);
    }
    this.requestViewFrame();
  }

  /** Moves the view by stage pixels (trackpad). */
  panBy(dx: number, dy: number): void {
    const canvas = this.canvas;
    if (this.disposed || !canvas) return;
    this.viewModel.panU += dx / Math.max(1, canvas.clientWidth) / this.viewModel.scaleU;
    this.viewModel.panV += dy / Math.max(1, canvas.clientHeight) / this.viewModel.scaleV;
    this.viewModel.clampPan(this.wrapsU(), 0.5);
    this.requestViewFrame();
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
    void this.callbacks.onGlobalRotationCommit(gy + dy, gp + dp, gr + dr);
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

  startCropGesture(handle: CropHandle, x: number, y: number): void {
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
    const rect = dragCrop(
      gesture.startRect,
      gesture.handle,
      (uv[0] - gesture.startUv[0]) * gesture.baseW,
      (uv[1] - gesture.startUv[1]) * gesture.baseH,
      { width: gesture.baseW, height: gesture.baseH },
      this.cropAspect,
    );
    this.pendingCrop = rect;
    this.scene.cropRect = rect;
  }

  private flushCropCommit(): Promise<void> | void {
    const rect = this.pendingCrop;
    this.pendingCrop = undefined;
    if (rect === undefined) return;
    return this.callbacks.onCropCommit(rect);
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
    return drawable.find((image) => photoCovers(image, world)) ?? null;
  }

  /** The photo at this place whose middle is nearest: in the finished picture
   * nothing lies on top. `among` leaves only some to choose from. */
  photoAt(x: number, y: number, among?: ReadonlySet<number>): SceneImage | null {
    const world = this.canvasPxToWorld(x, y);
    if (!world) return null;
    let best: SceneImage | null = null;
    let nearest = -Infinity;
    for (const image of this.scene.drawable()) {
      if (among && !among.has(image.id)) continue;
      const center = imageCenterWorld(image);
      const near = center[0] * world[0] + center[1] * world[1] + center[2] * world[2];
      if (near <= nearest || !photoCovers(image, world)) continue;
      best = image;
      nearest = near;
    }
    return best;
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
    this.settleTimer = window.setTimeout(
      () => {
        this.settleTimer = null;
        if (this.disposed) return;
        // Never under a gesture, and never for values the project lacks.
        if (this.framing && (this.gesture || this.live)) this.scheduleSettle();
        else this.callbacks.onSettleFrame();
      },
      this.framing ? STAGE_SETTLE_MS : SETTLE_DEBOUNCE_MS,
    );
  }

  /** A frame after a change of zoom or pan only. On the fitted stage the engine
   * frame moves along, so it can stay. */
  private requestViewFrame(): void {
    if (this.framing) this.renderer?.requestFrame();
    else this.requestFrame();
  }

  /** Whether an engine frame can lie on the live picture. */
  get engineFrameFits(): boolean {
    return this.framing ? !this.viewModel.isRotated : this.viewModel.isIdentity;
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

export type PeTool =
  | "select"
  | "pan"
  | "roll"
  | "mask"
  | "annotate"
  | "sampler"
  | "seam"
  /** Fitted stage: crop and turn the view. */
  | "frame"
  /** Fitted stage: select photos and move them. */
  | "photos"
  /** Fitted stage: move the view only. */
  | "look";

function geometryKey(state: ProjectStateResponse): string {
  const { editor, images, camera_solution } = state.project;
  return JSON.stringify([
    editor.projection,
    editor.projection_settings,
    editor.output_width,
    editor.output_height,
    editor.rectilinear_hfov_deg,
    editor.global_yaw_deg,
    editor.global_pitch_deg,
    editor.global_roll_deg,
    images.map((image) => [image.image.path, image.enabled]),
    camera_solution?.poses,
  ]);
}

/** What the light of the photos depends on, as far as a person sets it. */
function lightKey(state: ProjectStateResponse): string {
  return JSON.stringify(
    state.project.images.map((image) => [
      image.image.path,
      image.exposure_gain_rgb,
      image.wb_kelvin_offset,
      image.wb_tint_offset,
    ]),
  );
}

function photoCovers(image: SceneImage, world: Vec3): boolean {
  return Boolean(
    projectWorldDirToPixel({
      rotWorldFromCam: image.rotWorldFromCam,
      intrinsics: image.intrinsics,
      imgW: image.imgW,
      imgH: image.imgH,
      wdir: world,
      translation: image.translation,
      planeAxis: image.planeAxis,
    }),
  );
}

/** Turns the photo `grabbed` so that its place `from` comes to `to`, keeping
 * its roll; the others turn by as much. */
function movedPhotos(
  start: ReadonlyMap<number, PhotoAngles>,
  grabbed: number,
  from: Vec3,
  to: Vec3,
): Map<number, PhotoAngles> {
  const first = start.get(grabbed);
  if (!first) return new Map(start);
  const seen = transposeMulVec(rotationMatrixFromYawPitchRollDeg(...first), from);
  const [yaw, pitch] = turnTo(seen, to, first[2], first[1]);
  const [dYaw, dPitch] = [yaw - first[0], pitch - first[1]];
  return new Map(
    [...start].map(([id, angles]) => [
      id,
      [
        wrapDegrees(angles[0] + dYaw),
        Math.min(90, Math.max(-90, angles[1] + dPitch)),
        angles[2],
      ] satisfies PhotoAngles,
    ]),
  );
}

const wrapDegrees = (value: number): number => ((((value + 180) % 360) + 360) % 360) - 180;

function prefersReducedMotion(): boolean {
  return (
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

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
