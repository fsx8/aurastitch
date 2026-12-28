import { mulMat, transpose3 } from "../math/rotation";
/**
 * Frame loop: cull → per-image sample passes →
 * normalize/display. No React state on this path — a canvas element that
 * re-renders per pointermove is a bug (R-2 instrumented test); the frame
 * loop reads Scene/ViewModel and redraws on demand (rAF-coalesced).
 *
 * Warped mode: per-image draws, binary ownership (later `order` on top —
 * last on top), engine culls define coverage. Blended (and the seams base):
 * RGBA16F weighted accumulate + normalize + sRGB display with the view
 * exposure applied pre-encode (§8). Seams/wires draw their lines in the
 * overlay layer; their GL base is blended/warped respectively.
 */

import type { StageFit } from "../../picture/stage/viewport";
import { PROJECTION_ORDINAL, GlBackend, uploadMat3Rot } from "../gl/backend";
import { fisheyeThetaMaxRad, isFisheyeEquidistant } from "../math/lens";
import { bearingFromPixelForProjection, type ProjectionId } from "../math/projections";
import type { TextureCache } from "../textures";
import { seamMapIsValid, type DisplayMode, type Scene, type SceneImage } from "./Scene";
import { ViewModel } from "./ViewModel";

export type RenderStats = {
  lastFrameMs: number;
  frames: number;
  imagesDrawn: number;
  imagesCulled: number;
};

const WRAPPING_PROJECTIONS = new Set<string>([
  "spherical",
  "cylindrical",
  "mercator",
  "transverse_equirectangular",
  "transverse_cylindrical",
  "transverse_mercator",
  "vedutismo",
  "transverse_vedutismo",
]);

/** Centre, corners and edge middles, as shares of the image size. */
const CULL_POINTS: ReadonlyArray<readonly [number, number]> = [
  [0.5, 0.5],
  [0, 0],
  [0.5, 0],
  [1, 0],
  [1, 0.5],
  [1, 1],
  [0.5, 1],
  [0, 1],
  [0, 0.5],
];

export class Renderer {
  private backend: GlBackend;
  private rafId: number | null = null;
  private disposed = false;
  private resizeObserver: ResizeObserver | null = null;
  /** Set by webglcontextlost; the PE falls back to the engine-frame path. */
  contextLost = false;
  stats: RenderStats = { lastFrameMs: 0, frames: 0, imagesDrawn: 0, imagesCulled: 0 };
  onContextLost: (() => void) | null = null;
  onContextRestored: (() => void) | null = null;
  /** Called before every frame (the engine updates the fit). */
  onBeforeDraw: (() => void) | null = null;
  /** Called after every completed frame (overlay sync hook). */
  onAfterDraw: (() => void) | null = null;
  /** SeamMap label texture (seams mode) + the source object it was built
   * from (identity-checked per frame; nulled on backend replacement). */
  private seamTex: WebGLTexture | null = null;
  private seamRef: { width: number; height: number; labels: number[] } | null = null;

  constructor(
    private canvas: HTMLCanvasElement,
    private scene: Scene,
    private viewModel: ViewModel,
    private textures: TextureCache,
  ) {
    this.backend = new GlBackend(canvas);
    canvas.addEventListener("webglcontextlost", this.handleContextLost);
    canvas.addEventListener("webglcontextrestored", this.handleContextRestored);
    this.backend.gl.enable(this.backend.gl.DEPTH_TEST);
    if (typeof ResizeObserver !== "undefined") {
      this.resizeObserver = new ResizeObserver(() => this.requestFrame());
      this.resizeObserver.observe(canvas);
    }
  }

  private handleContextLost = (event: Event): void => {
    event.preventDefault();
    this.contextLost = true;
    this.onContextLost?.();
  };

  private handleContextRestored = (): void => {
    try {
      this.backend.dispose();
      this.backend = new GlBackend(this.canvas);
      this.backend.gl.enable(this.backend.gl.DEPTH_TEST);
      this.seamTex = null;
      this.seamRef = null;
      this.contextLost = false;
      this.onContextRestored?.();
      this.requestFrame();
    } catch {
      this.contextLost = true;
      this.onContextLost?.();
    }
  };

  /** rAF-coalesced redraw request (the interaction path calls this). */
  requestFrame(): void {
    if (this.disposed || this.rafId !== null) return;
    this.rafId = requestAnimationFrame(() => {
      this.rafId = null;
      this.draw();
    });
  }

  /** Draw one frame synchronously (also the CI readback path). */
  draw(): void {
    if (this.disposed || this.contextLost) return;
    const started = performance.now();
    this.onBeforeDraw?.();
    // The layout is in CSS pixels; WebGL needs the physical backing size.
    // Preserve explicit dimensions on detached fixture canvases (no layout).
    if (this.canvas.clientWidth > 0 && this.canvas.clientHeight > 0) {
      const dpr = window.devicePixelRatio || 1;
      const w = Math.max(1, Math.round(this.canvas.clientWidth * dpr));
      const h = Math.max(1, Math.round(this.canvas.clientHeight * dpr));
      if (this.canvas.width !== w) this.canvas.width = w;
      if (this.canvas.height !== h) this.canvas.height = h;
    }
    const width = this.canvas.width;
    const height = this.canvas.height;
    if (width === 0 || height === 0) return;

    this.drawScene(this.scene, this.viewModel, width, height);
    this.stats.lastFrameMs = performance.now() - started;
    this.stats.frames += 1;
    this.onAfterDraw?.();
  }

  /**
   * Small pictures of the same photos in other views, for buttons and lists.
   * They are drawn into a corner of the canvas and copied from there; the
   * normal frame follows at once, so nothing of it is seen.
   */
  snapshots(shots: Array<{ target: HTMLCanvasElement; scene: Scene; fit: StageFit }>): void {
    if (this.disposed || this.contextLost || this.canvas.width === 0) return;
    for (const { target, scene, fit } of shots) {
      const width = Math.min(target.width, this.canvas.width);
      const height = Math.min(target.height, this.canvas.height);
      const context = target.getContext("2d");
      if (!context || width === 0 || height === 0) continue;
      const viewModel = new ViewModel();
      viewModel.fit = fit;
      this.drawScene(scene, viewModel, width, height);
      context.clearRect(0, 0, target.width, target.height);
      context.drawImage(
        this.canvas,
        0,
        this.canvas.height - height,
        width,
        height,
        0,
        0,
        target.width,
        target.height,
      );
    }
    this.draw();
  }

  private drawScene(scene: Scene, vm: ViewModel, width: number, height: number): void {
    const gl = this.backend.gl;
    const mode: DisplayMode = scene.displayMode;
    const blended = mode === "blended" || mode === "seams";
    const drawable = scene.drawable();
    const visible = drawable.filter((image) => imageOnStage(image, scene, vm));
    this.stats.imagesDrawn = visible.length;
    this.stats.imagesCulled = drawable.length - visible.length;

    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, width, height);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

    if (blended) {
      this.backend.ensureAccum(width, height);
      this.backend.clearAccum();
      gl.disable(gl.DEPTH_TEST);
      // The per-image sample passes ACCUMULATE into the RGBA16F target:
      // premultiplied color·w + w added per pass (ONE, ONE), normalized by
      // Σw in the display pass. Without blending each pass would replace
      // the texel and blended/seams would render only the last image.
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.ONE, gl.ONE);
    } else {
      gl.disable(gl.BLEND);
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LESS);
      gl.depthMask(true);
    }

    // Warped draws back-to-front so the highest `order` wins the depth test;
    // blended order is irrelevant (weights accumulate).
    const ordered = [...visible].sort((a, b) => (blended ? a.order - b.order : b.order - a.order));

    const program = this.backend.sampleProgram;
    program.use();
    const view = scene.view;
    gl.uniform1i(program.loc("u_projection"), PROJECTION_ORDINAL[view.projection] ?? 0);
    gl.uniform2f(program.loc("u_base_size"), view.baseW, view.baseH);
    gl.uniform2f(program.loc("u_view_offset"), view.viewOffsetU, view.viewOffsetV);
    gl.uniform1f(program.loc("u_rect_hfov_rad"), (view.rectilinearHfovDeg * Math.PI) / 180);
    gl.uniform4f(
      program.loc("u_compression"),
      view.settings.equirectangular_compression,
      view.settings.cylindrical_compression,
      view.settings.mercator_compression,
      view.settings.vedutismo_compression,
    );
    gl.uniform2f(program.loc("u_view_center"), vm.centerU, vm.centerV);
    gl.uniform2f(program.loc("u_view_scale"), vm.scaleU, vm.scaleV);
    gl.uniform1f(program.loc("u_view_repeats"), vm.fit.repeats ? 1 : 0);
    uploadMat3Rot(gl, program.loc("u_view_rot"), vm.viewRotationMatrix());
    uploadMat3Rot(gl, program.loc("u_global_rot"), view.globalRot);
    // Mipmaps + lod bias mitigate strong-distortion aliasing at deep zoom (§12).
    gl.uniform1f(program.loc("u_lod_bias"), vm.zoom > 2 ? -0.5 : 0);

    for (const image of ordered) {
      const texture = this.textures.get(image.id);
      if (!texture) continue; // outline-only until the proxy upload lands
      this.bindImageUniforms(program, image);
      gl.uniform1f(program.loc("u_mode"), blended ? 1 : 0);
      // Exposure applies in the warped branch (straight-to-canvas); the
      // blended branch ignores it here — its display pass owns exposure.
      gl.uniform1f(program.loc("u_exposure_scale"), scene.exposureScale);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, texture);
      gl.uniform1i(program.loc("u_texture"), 0);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    }

    if (blended) {
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      gl.viewport(0, 0, width, height);
      // The display pass replaces the canvas content (accumulation is done).
      gl.disable(gl.BLEND);
      const display = this.backend.displayProgram;
      display.use();
      this.backend.bindAccumForSample(0);
      gl.uniform1i(display.loc("u_accum"), 0);
      gl.uniform1f(display.loc("u_exposure_scale"), scene.exposureScale);
      // Seams mode + a fresh SeamMap label map (§5.2 read): label boundaries
      // draw as seam lines in the display pass. Without a map the SVG
      // footprint-boundary fallback lines stand in.
      const seamMap = mode === "seams" ? scene.seamLabels : null;
      gl.activeTexture(gl.TEXTURE1);
      // u_seam_map MUST be pinned to unit 1 in every branch: a sampler uniform
      // left at its default (unit 0) would see the float accum texture there —
      // an integer-sampler/type mismatch that makes WebGL2 reject the whole
      // display draw (INVALID_OPERATION), leaving blended black. Found by the
      // GL-parity fixtures. An unbound (null) unit is legal.
      if (seamMapIsValid(seamMap)) {
        this.ensureSeamTexture(seamMap);
        if (this.seamTex) {
          gl.bindTexture(gl.TEXTURE_2D, this.seamTex);
          gl.uniform1i(display.loc("u_seam_map"), 1);
          gl.uniform2f(display.loc("u_seam_size"), seamMap.width, seamMap.height);
          gl.uniform4f(display.loc("u_seam_window"), ...this.seamWindow());
          gl.uniform1f(display.loc("u_has_seam"), 1);
        } else {
          gl.bindTexture(gl.TEXTURE_2D, null);
          gl.uniform1i(display.loc("u_seam_map"), 1);
          gl.uniform1f(display.loc("u_has_seam"), 0);
        }
      } else {
        gl.bindTexture(gl.TEXTURE_2D, null);
        gl.uniform1i(display.loc("u_seam_map"), 1);
        gl.uniform1f(display.loc("u_has_seam"), 0);
      }
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    }
  }

  /** Stage uv → uv of the label map, which covers the crop, not the canvas. */
  private seamWindow(): [number, number, number, number] {
    const { baseW, baseH } = this.scene.view;
    const crop = this.scene.cropRect ?? { x: 0, y: 0, width: baseW, height: baseH };
    const [u0, v0] = this.viewModel.stageToBaseUv(0, 0);
    const [u1, v1] = this.viewModel.stageToBaseUv(1, 1);
    const kx = baseW / crop.width;
    const ky = baseH / crop.height;
    return [
      (u1 - u0) * kx,
      (v1 - v0) * ky,
      u0 * kx - crop.x / crop.width,
      v0 * ky - crop.y / crop.height,
    ];
  }

  /** Upload (once per label-map object) the SeamMap labels as an R32UI texture. */
  private ensureSeamTexture(seamMap: { width: number; height: number; labels: number[] }): void {
    if (this.seamTex && this.seamRef === seamMap) return;
    const gl = this.backend.gl;
    if (this.seamTex) gl.deleteTexture(this.seamTex);
    const tex = gl.createTexture();
    if (!tex) {
      this.seamTex = null;
      this.seamRef = null;
      return;
    }
    const data = new Uint32Array(seamMap.labels.length);
    for (let i = 0; i < seamMap.labels.length; i++) data[i] = seamMap.labels[i] >>> 0;
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texImage2D(
      gl.TEXTURE_2D,
      0,
      gl.R32UI,
      seamMap.width,
      seamMap.height,
      0,
      gl.RED_INTEGER,
      gl.UNSIGNED_INT,
      data,
    );
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    this.seamTex = tex;
    this.seamRef = seamMap;
  }

  private bindImageUniforms(program: import("../gl/backend").GlProgram, image: SceneImage): void {
    const gl = this.backend.gl;
    uploadMat3Rot(gl, program.loc("u_cam_rot"), image.rotWorldFromCam);
    const t = image.translation;
    gl.uniform3f(program.loc("u_cam_translation"), t?.[0] ?? 0, t?.[1] ?? 0, t?.[2] ?? 0);
    gl.uniform1f(program.loc("u_viewpoint"), t ? 1 : 0);
    gl.uniform1i(
      program.loc("u_plane_axis"),
      image.planeAxis === "x" ? 0 : image.planeAxis === "y" ? 1 : 2,
    );
    gl.uniform2f(program.loc("u_img_size"), image.imgW, image.imgH);
    if (image.intrinsics.kind === "lens") {
      const p = image.intrinsics.lens;
      gl.uniform3f(program.loc("u_lens"), p.fx, p.fy, p.cx);
      gl.uniform3f(program.loc("u_lens2"), p.cy, p.k1, p.k2);
      gl.uniform3f(program.loc("u_lens3"), p.k3, p.p1, p.p2);
      gl.uniform1i(program.loc("u_has_lens"), 1);
      // ADR-0022 input lens model: 1 = equidistant fisheye (u_fov_theta_max
      // carries fov/2 in radians; the circle FORMAT only matters when
      // deriving f_eq from the published FoV, which the backend already did —
      // fx/fy ARE f_eq, so the sample pass needs the angle cull only).
      // 0 = the legacy pinhole+radtan path (arithmetically unchanged).
      gl.uniform1i(program.loc("u_lens_model"), isFisheyeEquidistant(p) ? 1 : 0);
      gl.uniform1f(program.loc("u_fov_theta_max"), fisheyeThetaMaxRad(p));
    } else {
      gl.uniform3f(
        program.loc("u_lens"),
        image.intrinsics.focalLengthPx,
        image.intrinsics.focalLengthPx,
        0,
      );
      gl.uniform3f(program.loc("u_lens2"), 0, 0, 0);
      gl.uniform3f(program.loc("u_lens3"), 0, 0, 0);
      gl.uniform1i(program.loc("u_has_lens"), 0);
      gl.uniform1i(program.loc("u_lens_model"), 0);
      gl.uniform1f(program.loc("u_fov_theta_max"), 0);
    }
    gl.uniform1f(program.loc("u_gain_r"), image.gainRgb[0]);
    gl.uniform1f(program.loc("u_gain_g"), image.gainRgb[1]);
    gl.uniform1f(program.loc("u_gain_b"), image.gainRgb[2]);
    gl.uniform3f(program.loc("u_white"), ...image.whiteRgb);
  }

  dispose(): void {
    this.disposed = true;
    this.resizeObserver?.disconnect();
    if (this.rafId !== null) cancelAnimationFrame(this.rafId);
    this.canvas.removeEventListener("webglcontextlost", this.handleContextLost);
    this.canvas.removeEventListener("webglcontextrestored", this.handleContextRestored);
    if (this.seamTex) this.backend.gl.deleteTexture(this.seamTex);
    this.seamTex = null;
    this.seamRef = null;
    this.backend.dispose();
  }
}

/**
 * Conservative on-screen test for the pass-cull: the box around the image's
 * centre and border must touch the stage. An image that reaches behind the
 * projection or across the wrap always draws.
 */
function imageOnStage(image: SceneImage, scene: Scene, viewModel: ViewModel): boolean {
  let u0 = Infinity;
  let v0 = Infinity;
  let u1 = -Infinity;
  let v1 = -Infinity;
  for (const [fx, fy] of CULL_POINTS) {
    const world = borderToWorld(image, fx, fy);
    const stage = world && worldToStage(scene, viewModel, world);
    if (!stage) return true;
    u0 = Math.min(u0, stage[0]);
    u1 = Math.max(u1, stage[0]);
    v0 = Math.min(v0, stage[1]);
    v1 = Math.max(v1, stage[1]);
  }
  const period = viewModel.scaleU;
  if (u1 - u0 > period * 0.5) return true;
  // The border bows outwards between the sampled points.
  const slackU = (u1 - u0) * 0.15 + 0.02;
  const slackV = (v1 - v0) * 0.15 + 0.02;
  if (v1 + slackV < 0 || v0 - slackV > 1) return false;
  const wraps = viewModel.fit.repeats && isWrapping(scene.view.projection);
  const copies = wraps ? Math.ceil(1 / period) + 1 : 0;
  for (let k = -copies; k <= copies; k += 1) {
    if (u1 + k * period + slackU >= 0 && u0 + k * period - slackU <= 1) return true;
  }
  return false;
}

/** World dir → stage uv through global + view rotations and the projection
 * picking inverse; neither wrapped nor clipped to the stage. */
export function worldToStage(
  scene: Scene,
  viewModel: ViewModel,
  world: [number, number, number],
): [number, number] | null {
  const view = scene.view;
  const composite = mulMat(viewModel.viewRotationMatrix(), view.globalRot);
  const viewDir = transposeMulVec(transpose3(composite), world);
  const base = bearingFromPixelForProjection(
    view.projection as ProjectionId,
    view.settings,
    view.baseW,
    view.baseH,
    viewDir,
    view.rectilinearHfovDeg,
    view.viewOffsetU,
    view.viewOffsetV,
  );
  if (!base) return null;
  // Texel-center convention, matching the GL forward map: stage pixel x has
  // v_uv = (x + 0.5)/w, and basePx = uv*W - 0.5 (engine integer grid).
  return viewModel.baseToStageUv(
    (base[0] + 0.5) / Math.max(1, view.baseW),
    (base[1] + 0.5) / Math.max(1, view.baseH),
  );
}

/** World direction of the image center: R·(0,0,1), the third column of R. */
export function imageCenterWorld(image: SceneImage): [number, number, number] {
  const r = image.rotWorldFromCam;
  return [r[0][2], r[1][2], r[2][2]];
}

/** Border sample (fractional coords) → world dir via the camera map. */
export function borderToWorld(
  image: SceneImage,
  fx: number,
  fy: number,
): [number, number, number] | null {
  // Source pixel → camera bearing is iterative (undistort); for the cull we
  // approximate with the pinhole direction on the undistorted-unknown basis:
  // sufficient for the conservative pass cull (the GL pass is the exact map).
  const intrinsics = image.intrinsics;
  let x = 0;
  let y = 0;
  if (intrinsics.kind === "lens") {
    const f = (intrinsics.lens.fx + intrinsics.lens.fy) * 0.5;
    if (!(f > 0)) return null;
    x = (fx * (image.imgW - 1) - intrinsics.lens.cx) / f;
    y = (fy * (image.imgH - 1) - intrinsics.lens.cy) / f;
  } else {
    const f = intrinsics.focalLengthPx;
    if (!(f > 0)) return null;
    x = (fx * (image.imgW - 1) - (image.imgW - 1) * 0.5) / f;
    y = (fy * (image.imgH - 1) - (image.imgH - 1) * 0.5) / f;
  }
  // Image rows go down, the camera's y axis goes up.
  const bearing: [number, number, number] = [x, -y, 1];
  const n = Math.hypot(x, y, 1);
  if (!(n > 0)) return null;
  const b: [number, number, number] = [bearing[0] / n, bearing[1] / n, bearing[2] / n];
  const r = image.rotWorldFromCam;
  // world = R * bearing (row-major application)
  return [
    r[0][0] * b[0] + r[0][1] * b[1] + r[0][2] * b[2],
    r[1][0] * b[0] + r[1][1] * b[1] + r[1][2] * b[2],
    r[2][0] * b[0] + r[2][1] * b[1] + r[2][2] * b[2],
  ];
}

function isWrapping(projection: string): boolean {
  return WRAPPING_PROJECTIONS.has(projection);
}

/** mᵀ·v for row-major m (the engine's transposed rotation application). */
function transposeMulVec(m: number[][], v: [number, number, number]): [number, number, number] {
  return [
    m[0][0] * v[0] + m[1][0] * v[1] + m[2][0] * v[2],
    m[0][1] * v[0] + m[1][1] * v[1] + m[2][1] * v[2],
    m[0][2] * v[0] + m[1][2] * v[1] + m[2][2] * v[2],
  ];
}
