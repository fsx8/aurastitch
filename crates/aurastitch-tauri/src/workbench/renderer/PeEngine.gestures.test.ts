/**
 * Gesture-table regressions: the
 * canvas handles route to the engine's semantic gestures — crop handle drag
 * → debounced-crop commit (`editor_set_crop_rect` via onCropCommit), FoV edge
 * box → `editor_set_rectilinear_hfov` (onRectHfovCommit), center triangle +
 * roll tool → `editor_set_rotation` (onGlobalRotationCommit), and the
 * canvas-edge drag stays view-local (no commit callbacks at all).
 *
 * Pure engine harness: a stub canvas (jsdom has no layout), gl = null (no
 * renderer), project state via the shared test fixture.
 */

import { describe, expect, it, vi } from "vite-plus/test";
import { makeState, type ProjectStateResponse } from "../../test/appTestHarness";
import type { SeamStroke } from "../panoramaEditor/seam/seamTool";
import {
  worldDirForBaseOutput,
  mulMatVec,
  yawPitchDegForWorldDir,
  type ProjectionId,
} from "./math/projections";
import { rotationMatrixFromYawPitchRollDeg } from "./math/rotation";
import { PeEngine } from "./PeEngine";

const W = 1024;
const H = 512;

function stubCanvas(): HTMLCanvasElement {
  const canvas = document.createElement("canvas");
  Object.defineProperty(canvas, "clientWidth", { value: W, configurable: true });
  Object.defineProperty(canvas, "clientHeight", { value: H, configurable: true });
  return canvas;
}

type Harness = {
  engine: PeEngine;
  rotation: ReturnType<typeof vi.fn>;
  crop: ReturnType<typeof vi.fn>;
  hfov: ReturnType<typeof vi.fn>;
  settled: ReturnType<typeof vi.fn>;
  sample: ReturnType<typeof vi.fn>;
  seamStroke: ReturnType<typeof vi.fn>;
};

function makeEngine(state: ProjectStateResponse): Harness {
  const rotation = vi.fn();
  const crop = vi.fn();
  const hfov = vi.fn();
  const settled = vi.fn();
  const sample = vi.fn();
  const seamStroke = vi.fn();
  const engine = new PeEngine({
    onPoseCommit: vi.fn(),
    onGlobalRotationCommit: rotation,
    onCropCommit: crop,
    onRectHfovCommit: hfov,
    onSamplePick: sample,
    onSeamStrokeCommit: seamStroke,
    onSettledChange: settled,
    onSettleFrame: vi.fn(),
    onLiveFrame: vi.fn(),
    onContextLost: vi.fn(),
    onContextRestored: vi.fn(),
  });
  engine.attach(stubCanvas(), null);
  engine.syncProject(state, null, null);
  return { engine, rotation, crop, hfov, settled, sample, seamStroke };
}

function stateWith(overrides: Record<string, unknown>): ProjectStateResponse {
  const state = makeState([
    { path: "/abs/a.png", enabled: true },
    { path: "/abs/b.png", enabled: true },
  ]);
  Object.assign(state.project.editor, overrides);
  return state;
}

describe("PE gesture table (R-3): canvas handles route to engine gestures", () => {
  it("world picking round-trips with global and view rotations, pan and zoom", () => {
    const { engine } = makeEngine(makeState([{ path: "/abs/a.png" }]));
    engine.scene.view.globalRot = rotationMatrixFromYawPitchRollDeg(17, -9, 4);
    engine.viewModel.yawDeg = -12;
    engine.viewModel.pitchDeg = 7;
    engine.viewModel.rollDeg = 11;
    engine.viewModel.panU = 0.06;
    engine.viewModel.panV = -0.02;
    engine.viewModel.zoom = 1.4;
    // Independent GLSL oracle: the shader applies V^T first, then G^T.
    // A round trip alone cannot detect both directions sharing the wrong order.
    const view = engine.scene.view;
    const ray = worldDirForBaseOutput(
      view.projection as ProjectionId,
      view.settings,
      view.baseW,
      view.baseH,
      ((400.5 / W - 0.5) / engine.viewModel.zoom + 0.5 + engine.viewModel.panU) * view.baseW - 0.5,
      ((200.5 / H - 0.5) / engine.viewModel.zoom + 0.5 + engine.viewModel.panV) * view.baseH - 0.5,
      view.rectilinearHfovDeg,
      view.viewOffsetU,
      view.viewOffsetV,
    );
    const transposeApply = (m: number[][], v: number[]) =>
      [0, 1, 2].map((c) => m[0][c] * v[0] + m[1][c] * v[1] + m[2][c] * v[2]);
    const expected = transposeApply(
      view.globalRot,
      transposeApply(engine.viewModel.viewRotationMatrix(), ray),
    );
    engine
      .canvasPxToWorld(400, 200)!
      .forEach((value, i) => expect(value).toBeCloseTo(expected[i], 12));
    for (const [x, y] of [
      [400, 200],
      [600, 300],
      [250, 180],
    ]) {
      const world = engine.canvasPxToWorld(x, y)!;
      const uv = engine.worldToCanvasUvPublic(world)!;
      expect(uv).not.toBeNull();
      expect(uv[0]).toBeCloseTo((x + 0.5) / W, 8);
      expect(uv[1]).toBeCloseTo((y + 0.5) / H, 8);
    }
    engine.dispose();
  });

  it("crop corner drag resizes the rect and commits on release", () => {
    const state = stateWith({ crop_rect: { x: 48, y: 32, width: 320, height: 192 } });
    const { engine, crop } = makeEngine(state);
    const rect = engine.scene.cropRect!;
    const box = engine.cropRectToCanvas(rect)!;
    // The bottom-right handle in canvas pixels (identity view).
    const hx = box[2] * W;
    const hy = box[3] * H;

    engine.onPointerDown({
      button: 0,
      x: hx,
      y: hy,
      shift: false,
      tool: "pan",
      cropEditable: true,
    });
    // The corner grabbed the resize gesture.
    engine.onPointerMove(hx + 40, hy + 20);
    engine.onPointerUp();

    expect(crop).toHaveBeenCalledTimes(1);
    const committed = crop.mock.calls[0][0] as {
      x: number;
      y: number;
      width: number;
      height: number;
    };
    expect(committed.width).toBeGreaterThan(320);
    expect(committed.height).toBeGreaterThan(192);
  });

  it("dragging inside the crop rect moves it without resizing", () => {
    const state = stateWith({ crop_rect: { x: 48, y: 32, width: 320, height: 192 } });
    const { engine, crop } = makeEngine(state);
    const box = engine.cropRectToCanvas(engine.scene.cropRect!)!;
    const cx = ((box[0] + box[2]) / 2) * W;
    const cy = ((box[1] + box[3]) / 2) * H;

    engine.onPointerDown({
      button: 0,
      x: cx,
      y: cy,
      shift: false,
      tool: "pan",
      cropEditable: true,
    });
    engine.onPointerMove(cx + 30, cy + 15);
    engine.onPointerUp();

    expect(crop).toHaveBeenCalledTimes(1);
    const committed = crop.mock.calls[0][0] as { x: number; width: number; height: number };
    expect(committed.x).toBeGreaterThan(48);
    expect(committed.width).toBe(320);
    expect(committed.height).toBe(192);
  });

  it("rectilinear FoV edge box drag commits a narrowed hfov", () => {
    const state = stateWith({ projection: "Rectilinear", rectilinear_hfov_deg: 90 });
    const { engine, hfov } = makeEngine(state);
    expect(engine.scene.view.projection).toBe("rectilinear");

    // The right-edge FoV handle (mid-height), dragged toward the center.
    engine.onPointerDown({
      button: 0,
      x: W - 6,
      y: H / 2,
      shift: false,
      tool: "pan",
      cropEditable: true,
    });
    engine.onPointerMove(W * 0.75, H / 2);
    engine.onPointerUp();

    expect(hfov).toHaveBeenCalledTimes(1);
    const committed = hfov.mock.calls[0][0] as number;
    expect(committed).toBeGreaterThan(1);
    expect(committed).toBeLessThan(90);
  });

  it("center triangle drag commits a global rotation (editor_set_rotation path)", () => {
    const { engine, rotation } = makeEngine(
      makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]),
    );
    const cx = W / 2;
    const ty = H - 8;

    engine.onPointerDown({
      button: 0,
      x: cx,
      y: ty,
      shift: false,
      tool: "pan",
      cropEditable: true,
    });
    engine.onPointerMove(cx + 40, ty - 20);
    engine.onPointerUp();

    expect(rotation).toHaveBeenCalledTimes(1);
    const [yaw, pitch] = rotation.mock.calls[0] as [number, number, number];
    expect(Math.abs(yaw) + Math.abs(pitch)).toBeGreaterThan(0);
  });

  it("canvas-edge drag rolls view-locally and commits NOTHING", () => {
    const { engine, rotation, crop, hfov } = makeEngine(
      makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]),
    );
    // Left edge, away from the triangle and any handle (spherical view: no
    // FoV boxes; no crop rect in the fixture).
    engine.onPointerDown({
      button: 0,
      x: 4,
      y: H / 2,
      shift: false,
      tool: "pan",
      cropEditable: true,
    });
    for (let i = 0; i < 8; i++) engine.onPointerMove(4, 4 + i * 4);
    engine.onPointerUp();

    expect(engine.viewModel.rollDeg).not.toBe(0);
    expect(rotation).not.toHaveBeenCalled();
    expect(crop).not.toHaveBeenCalled();
    expect(hfov).not.toHaveBeenCalled();
  });

  it("the roll tool drag commits a global roll delta", () => {
    const { engine, rotation } = makeEngine(
      makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]),
    );
    engine.onPointerDown({
      button: 0,
      x: W / 2,
      y: H / 2,
      shift: false,
      tool: "roll",
      cropEditable: true,
    });
    engine.onPointerMove(W / 2 + 120, H / 2);
    engine.onPointerUp();

    expect(rotation).toHaveBeenCalledTimes(1);
    const [, , roll] = rotation.mock.calls[0] as [number, number, number];
    expect(Math.abs(roll)).toBeGreaterThan(1);
  });

  it("double-click outside the crop rect clears it (cropEditable)", () => {
    const state = stateWith({ crop_rect: { x: 48, y: 32, width: 320, height: 192 } });
    const { engine, crop } = makeEngine(state);
    // A point clearly outside the crop box.
    engine.onDoubleClick(4, 4, true);
    expect(crop).toHaveBeenCalledWith(null);
    expect(engine.scene.cropRect).toBeNull();
  });

  it("double-click with no crop recenters view-locally (unchanged behavior)", () => {
    const { engine, rotation, crop } = makeEngine(
      makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]),
    );
    engine.onDoubleClick(W / 2, H / 2, true);
    expect(crop).not.toHaveBeenCalled();
    expect(rotation).not.toHaveBeenCalled();
    // Recenter is view-local: the view rotation moved off identity.
    const vm = engine.viewModel;
    expect(vm.yawDeg !== 0 || vm.pitchDeg !== 0).toBe(true);
  });

  it("double-click recenters onto the clicked world under a non-identity globalRot", () => {
    // REGRESSION: the shipped recenter solved V' = Gᵀ·R(yawPitch(world))
    // from the wrong premise (G·V)ᵀ·(0,0,1) = world — exact only for identity
    // G. With global pitch 90° and identity view it recentered the canvas
    // center onto the GLOBAL-up bearing instead of the clicked world, so this
    // test FAILS against that old code.
    const { engine } = makeEngine(makeState([{ path: "/abs/a.png" }]));
    engine.scene.view.globalRot = rotationMatrixFromYawPitchRollDeg(0, 90, 0);

    // Off-center double-click (identity view, identity pan/zoom).
    const x = 640;
    const y = 256;
    const clicked = engine.canvasPxToWorld(x, y)!;
    engine.onDoubleClick(x, y);

    // Contract: V' = R(yawPitchDegForWorldDir(G·clicked)) — the view
    // yaw/pitch of the global-rotated clicked direction (no Gᵀ term).
    const viewLocal = mulMatVec(engine.scene.view.globalRot, clicked);
    const [yaw, pitch] = yawPitchDegForWorldDir(viewLocal);
    const expected = rotationMatrixFromYawPitchRollDeg(yaw, pitch, 0);
    const actual = engine.viewModel.viewRotationMatrix();
    for (let r = 0; r < 3; r += 1) {
      for (let c = 0; c < 3; c += 1) {
        expect(actual[r][c]).toBeCloseTo(expected[r][c], 6);
      }
    }

    // End-to-end: the exact center-ray canvas pixel (511.5, 255.5 picks the
    // (0,0,1) ray through the texel-center grid) must now map back onto the
    // clicked world direction, i.e. (V'·G)ᵀ·(0,0,1) = clicked world.
    const center = engine.canvasPxToWorld(W / 2 - 0.5, H / 2 - 0.5)!;
    center.forEach((value, i) => expect(value).toBeCloseTo(clicked[i], 6));
    engine.dispose();
  });

  // ---- Color sampler: click → output uv, never a gesture ----

  it("sampler click reports the canvas point as output uv (no crop)", () => {
    const { engine, sample, crop, rotation } = makeEngine(
      makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]),
    );
    engine.onPointerDown({ button: 0, x: W / 2, y: H / 2, shift: false, tool: "sampler" });
    engine.onPointerMove(W / 2 + 30, H / 2 + 10);
    engine.onPointerUp();

    expect(sample).toHaveBeenCalledTimes(1);
    const [u, v] = sample.mock.calls[0] as [number, number];
    // The canvas center ≈ the middle of the output (base 2048x1024).
    expect(u).toBeCloseTo(0.5, 2);
    expect(v).toBeCloseTo(0.5, 2);
    // Sampling never starts a gesture or commits project state.
    expect(crop).not.toHaveBeenCalled();
    expect(rotation).not.toHaveBeenCalled();
  });

  it("sampler click inside the crop rect samples instead of moving it, clamped into the rect", () => {
    const state = stateWith({ crop_rect: { x: 48, y: 32, width: 320, height: 192 } });
    const { engine, sample, crop } = makeEngine(state);
    const box = engine.cropRectToCanvas(engine.scene.cropRect!)!;
    const cx = ((box[0] + box[2]) / 2) * W;
    const cy = ((box[1] + box[3]) / 2) * H;

    engine.onPointerDown({
      button: 0,
      x: cx,
      y: cy,
      shift: false,
      tool: "sampler",
      cropEditable: true,
    });
    engine.onPointerMove(cx + 30, cy + 15);
    engine.onPointerUp();

    // The fixture rect sits right of the canvas center, so the click's base
    // uv falls outside the 320px-wide rect and the output uv clamps to 1.
    expect(sample).toHaveBeenCalledTimes(1);
    const [u, v] = sample.mock.calls[0] as [number, number];
    expect(u).toBeLessThanOrEqual(1);
    expect(u).toBeGreaterThanOrEqual(0);
    expect(v).toBeLessThanOrEqual(1);
    expect(v).toBeGreaterThanOrEqual(0);
    expect(crop).not.toHaveBeenCalled();
  });
});

// ---------------------------------------------------------------------------
// Seam painting and the color sampler
// must author PROJECT base coordinates through the full picking chain —
// canvas px → world with the view-local rotation undone (the audit's fixed
// world-to-canvas chain), then world → base px with the GLOBAL rotation only,
// with u wrapped modulo baseW on wrapping projections.
//
// The expectations below are computed by hand from elementary math (an
// analytic spherical ray + atan2/asin inverse + first-principles euler
// matrices) — NOT through the engine's projection helpers — so a shared
// mistake cannot pass both sides.
// ---------------------------------------------------------------------------

/** First-principles euler matrix, R = R_yaw · R_pitch · R_roll (intrinsic,
 * right-handed — the documented panorama.rs convention). Independent of the
 * engine's `rotationMatrixFromYawPitchRollDeg`. */
function oracleEuler(yawDeg: number, pitchDeg: number, rollDeg: number): number[][] {
  const y = (yawDeg * Math.PI) / 180;
  const p = (pitchDeg * Math.PI) / 180;
  const r = (rollDeg * Math.PI) / 180;
  const ry = [
    [Math.cos(y), 0, Math.sin(y)],
    [0, 1, 0],
    [-Math.sin(y), 0, Math.cos(y)],
  ];
  const rx = [
    [1, 0, 0],
    [0, Math.cos(p), -Math.sin(p)],
    [0, Math.sin(p), Math.cos(p)],
  ];
  const rz = [
    [Math.cos(r), -Math.sin(r), 0],
    [Math.sin(r), Math.cos(r), 0],
    [0, 0, 1],
  ];
  const mul = (a: number[][], b: number[][]): number[][] =>
    a.map((row) => b[0].map((_, j) => row.reduce((sum, v, k) => sum + v * b[k][j], 0)));
  return mul(ry, mul(rx, rz));
}

/** mᵀ · v (the engine convention: rotations apply as their transpose to
 * output directions). */
function oracleTransposeApply(
  m: number[][],
  v: [number, number, number],
): [number, number, number] {
  return [0, 1, 2].map((c) => m[0][c] * v[0] + m[1][c] * v[1] + m[2][c] * v[2]) as [
    number,
    number,
    number,
  ];
}

/** m · v (row-major multiply). */
function oracleMulVec(m: number[][], v: [number, number, number]): [number, number, number] {
  return [0, 1, 2].map((r) => m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2]) as [
    number,
    number,
    number,
  ];
}

/** Analytic spherical ray for a canvas point (identity pan/zoom, zero
 * compression, texel-center grid) — mirrors warp.rs formulas, not the TS port. */
function oracleSphericalRay(
  x: number,
  y: number,
  baseW: number,
  baseH: number,
): [number, number, number] {
  const bu = (x + 0.5) / W;
  const bv = (y + 0.5) / H;
  const u0 = (bu * baseW - 0.5) / (baseW - 1);
  const v0 = (bv * baseH - 0.5) / (baseH - 1);
  const lon = (u0 - 0.5) * 2 * Math.PI;
  // warp.rs: t = (0.5 - v)·2, lat = t·π/2 (zero compression).
  const lat = (0.5 - v0) * 2 * (Math.PI / 2);
  return [Math.cos(lat) * Math.sin(lon), Math.sin(lat), Math.cos(lat) * Math.cos(lon)];
}

/** Analytic spherical inverse: world direction → base px (texel-center grid,
 * (W-1) denominators, u wrapped into [0,1)). */
function oracleSphericalBasePx(
  world: [number, number, number],
  baseW: number,
  baseH: number,
): [number, number] {
  const norm = Math.hypot(world[0], world[1], world[2]);
  const lon = Math.atan2(world[0], world[2]);
  const lat = Math.asin(world[1] / norm);
  let u = lon / (2 * Math.PI) + 0.5;
  u = ((u % 1) + 1) % 1;
  const v = 0.5 - lat / Math.PI;
  return [u * (baseW - 1), v * (baseH - 1)];
}

/** The engine's seam dab for one canvas point (paint → commit → first dab). */
function seamDabAt(
  engine: PeEngine,
  x: number,
  y: number,
  seamStroke: ReturnType<typeof vi.fn>,
): SeamStroke {
  seamStroke.mockClear();
  engine.onPointerDown({
    button: 0,
    x,
    y,
    shift: false,
    tool: "seam",
    seam: { imageId: 0, erase: false, radius: 12 },
  });
  engine.onPointerUp();
  expect(seamStroke).toHaveBeenCalledTimes(1);
  return seamStroke.mock.calls[0][0] as SeamStroke;
}

describe("seam/sampler authoring coordinates (view-local rotation + wrap)", () => {
  const baseW = 2048;
  const baseH = 1024;

  it("a roll-90 view brush lands at the hand-computed rotated base pixel", () => {
    const { engine, seamStroke } = makeEngine(makeState([{ path: "/abs/a.png" }]));
    // View-local roll 90°, identity global rotation, identity pan/zoom.
    const viewRot = oracleEuler(0, 0, 90);
    engine.viewModel.yawDeg = 0;
    engine.viewModel.pitchDeg = 0;
    engine.viewModel.rollDeg = 90;

    const x = 768;
    const y = 256;
    // Independent chain: canvas px → ray (identity pan/zoom) → world = Vᵀ·ray
    // (G = identity) → base px via the analytic spherical inverse.
    const ray = oracleSphericalRay(x, y, baseW, baseH);
    const world = oracleTransposeApply(viewRot, ray);
    const expected = oracleSphericalBasePx(world, baseW, baseH);

    const stroke = seamDabAt(engine, x, y, seamStroke);
    expect(stroke.dabs).toHaveLength(1);
    // Roll 90° must move the dab: it cannot sit at the unrotated position
    // (base px of the plain canvas point), and it matches the oracle exactly.
    const unrotated = oracleSphericalBasePx(oracleSphericalRay(x, y, baseW, baseH), baseW, baseH);
    expect(stroke.dabs[0].x).not.toBeCloseTo(unrotated[0], 3);
    expect(stroke.dabs[0].y).not.toBeCloseTo(unrotated[1], 3);
    expect(stroke.dabs[0].x).toBeCloseTo(expected[0], 6);
    expect(stroke.dabs[0].y).toBeCloseTo(expected[1], 6);
    engine.dispose();
  });

  it("nonzero global yaw/pitch/roll + view yaw/pitch/roll brush matches the oracle", () => {
    const { engine, seamStroke } = makeEngine(makeState([{ path: "/abs/a.png" }]));
    const globalRot = oracleEuler(30, 10, 5);
    const viewRot = oracleEuler(-12, 7, 11);
    engine.scene.view.globalRot = globalRot as unknown as typeof engine.scene.view.globalRot;
    engine.viewModel.yawDeg = -12;
    engine.viewModel.pitchDeg = 7;
    engine.viewModel.rollDeg = 11;
    engine.viewModel.panU = 0.06;
    engine.viewModel.panV = -0.02;
    engine.viewModel.zoom = 1.4;

    const x = 400;
    const y = 200;
    // Canvas px → baseUv (pan/zoom window) → ray → world = Gᵀ·(Vᵀ·ray)
    // → base px (G only). All steps elementary math.
    const bu = (x + 0.5) / W;
    const bv = (y + 0.5) / H;
    const basePxX =
      ((bu - 0.5) / engine.viewModel.zoom + 0.5 + engine.viewModel.panU) * baseW - 0.5;
    const basePxY =
      ((bv - 0.5) / engine.viewModel.zoom + 0.5 + engine.viewModel.panV) * baseH - 0.5;
    const u0 = basePxX / (baseW - 1);
    const v0 = basePxY / (baseH - 1);
    const lon = (u0 - 0.5) * 2 * Math.PI;
    const lat = (0.5 - v0) * 2 * (Math.PI / 2);
    const ray: [number, number, number] = [
      Math.cos(lat) * Math.sin(lon),
      Math.sin(lat),
      Math.cos(lat) * Math.cos(lon),
    ];
    // world = Gᵀ·(Vᵀ·ray); the authoring inverse then re-applies G
    // (ray_base = G·world), so the global rotation cancels — the stored base
    // canvas is un-rotated and the authored pixel must not depend on it.
    const world = oracleTransposeApply(globalRot, oracleTransposeApply(viewRot, ray));
    const rayBase = oracleMulVec(globalRot, world);
    const expected = oracleSphericalBasePx(rayBase, baseW, baseH);

    const stroke = seamDabAt(engine, x, y, seamStroke);
    expect(stroke.dabs).toHaveLength(1);
    expect(stroke.dabs[0].x).toBeCloseTo(expected[0], 6);
    expect(stroke.dabs[0].y).toBeCloseTo(expected[1], 6);
    engine.dispose();
  });

  it("panning across the ±180° seam wraps the dab column instead of clamping", () => {
    const { engine, seamStroke } = makeEngine(makeState([{ path: "/abs/a.png" }]));
    // The visible window is base uv [0.7, 1.7]: canvas positions past
    // u = 0.3 display the wrapped (0..0.7) side of the ±180° seam.
    engine.viewModel.panU = 0.7;

    const x = 900; // canvas u ≈ 0.879 → baseUv ≈ 1.579 (past the seam edge)
    const y = 256;
    const bu = (x + 0.5) / W;
    const bv = (y + 0.5) / H;
    const unwrappedUv = bu - 0.5 + 0.5 + engine.viewModel.panU;
    expect(unwrappedUv).toBeGreaterThan(1); // genuinely across the seam
    const wrappedU = ((unwrappedUv % 1) + 1) % 1;
    // Hand expectation: the wrapped column's base px (identical ray).
    const expectedX = wrappedU * baseW - 0.5;

    const stroke = seamDabAt(engine, x, y, seamStroke);
    expect(stroke.dabs).toHaveLength(1);
    expect(stroke.dabs[0].x).toBeGreaterThanOrEqual(0);
    expect(stroke.dabs[0].x).toBeLessThan(baseW);
    expect(stroke.dabs[0].x).toBeCloseTo(expectedX, 6);
    expect(stroke.dabs[0].y).toBeCloseTo((bv - 0.5 + 0.5) * baseH - 0.5, 6);
    engine.dispose();
  });

  it("the eraser shares the corrected authoring chain", () => {
    const { engine, seamStroke } = makeEngine(makeState([{ path: "/abs/a.png" }]));
    engine.viewModel.rollDeg = 90;
    const viewRot = oracleEuler(0, 0, 90);
    const ray = oracleSphericalRay(500, 300, baseW, baseH);
    const expected = oracleSphericalBasePx(oracleTransposeApply(viewRot, ray), baseW, baseH);

    seamStroke.mockClear();
    engine.onPointerDown({
      button: 0,
      x: 500,
      y: 300,
      shift: false,
      tool: "seam",
      seam: { imageId: 0, erase: true, radius: 8 },
    });
    engine.onPointerUp();
    expect(seamStroke).toHaveBeenCalledTimes(1);
    const stroke = seamStroke.mock.calls[0][0] as SeamStroke;
    expect(stroke.erase).toBe(true);
    expect(stroke.dabs).toHaveLength(1);
    expect(stroke.dabs[0].x).toBeCloseTo(expected[0], 6);
    expect(stroke.dabs[0].y).toBeCloseTo(expected[1], 6);
    engine.dispose();
  });

  it("one drag stays ONE stroke commit (undo coalescing unchanged)", () => {
    const { engine, seamStroke } = makeEngine(makeState([{ path: "/abs/a.png" }]));
    engine.viewModel.rollDeg = 45;
    engine.onPointerDown({
      button: 0,
      x: 100,
      y: 100,
      shift: false,
      tool: "seam",
      seam: { imageId: 0, erase: false, radius: 12 },
    });
    for (let i = 1; i <= 5; i += 1) engine.onPointerMove(100 + i * 10, 100 + i * 5);
    engine.onPointerUp();
    expect(seamStroke).toHaveBeenCalledTimes(1);
    const stroke = seamStroke.mock.calls[0][0] as SeamStroke;
    expect(stroke.dabs).toHaveLength(6);
    // All dabs stay on the wrapped base grid.
    for (const dab of stroke.dabs) {
      expect(dab.x).toBeGreaterThanOrEqual(0);
      expect(dab.x).toBeLessThan(baseW);
    }
    engine.dispose();
  });

  it("sampler picks the wrapped, rotation-corrected output uv", () => {
    const { engine, sample } = makeEngine(makeState([{ path: "/abs/a.png" }]));
    engine.viewModel.panU = 0.7;
    const x = 900;
    const y = 256;
    const bu = (x + 0.5) / W;
    const bv = (y + 0.5) / H;
    const unwrappedUv = bu - 0.5 + 0.5 + engine.viewModel.panU;
    const wrappedU = ((unwrappedUv % 1) + 1) % 1;
    // No crop: output uv = baseX / (base - 1) on the sampler's uv grid
    // (baseX = baseUv·W), clamped into [0,1].
    const expectedU = Math.min(1, Math.max(0, (wrappedU * baseW) / (baseW - 1)));
    const expectedV = Math.min(1, Math.max(0, (bv * baseH) / (baseH - 1)));

    engine.onPointerDown({ button: 0, x, y, shift: false, tool: "sampler" });
    engine.onPointerUp();

    expect(sample).toHaveBeenCalledTimes(1);
    const [u, v] = sample.mock.calls[0] as [number, number];
    expect(u).toBeCloseTo(expectedU, 6);
    expect(v).toBeCloseTo(expectedV, 6);
    // Without the wrap the un-wrapped uv (1.58) would clamp to exactly 1.
    expect(u).toBeLessThan(1);
    engine.dispose();
  });

  it("sampler respects the view rotation (rolled view picks the rotated pixel)", () => {
    const { engine, sample } = makeEngine(makeState([{ path: "/abs/a.png" }]));
    engine.viewModel.rollDeg = 90;
    const viewRot = oracleEuler(0, 0, 90);
    const ray = oracleSphericalRay(768, 256, baseW, baseH);
    const world = oracleTransposeApply(viewRot, ray);
    const [bx, by] = oracleSphericalBasePx(world, baseW, baseH);
    // baseX = baseUv·W = basePx + 0.5 (texel-center back to the uv grid).
    const expectedU = Math.min(1, Math.max(0, (bx + 0.5) / (baseW - 1)));
    const expectedV = Math.min(1, Math.max(0, (by + 0.5) / (baseH - 1)));

    engine.onPointerDown({ button: 0, x: 768, y: 256, shift: false, tool: "sampler" });
    engine.onPointerUp();

    const [u, v] = sample.mock.calls[0] as [number, number];
    expect(u).toBeCloseTo(expectedU, 6);
    expect(v).toBeCloseTo(expectedV, 6);
    engine.dispose();
  });
});
