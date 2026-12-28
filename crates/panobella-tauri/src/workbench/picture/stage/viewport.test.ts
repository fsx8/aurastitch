import { describe, expect, it, vi } from "vite-plus/test";
import type { PanobellaProjectV1, ProjectStateResponse } from "../../../app/types";
import { projectionWireValue } from "../../renderer/interop";
import { PROJECTION_DROPDOWN_ORDER } from "../../renderer/math/projections";
import { PeEngine } from "../../renderer/PeEngine";
import {
  cropWithSurroundings,
  evenInsets,
  fitRect,
  growRect,
  mixFits,
  sameFit,
  WHOLE_BASE,
} from "./viewport";

const STAGE = { width: 1000, height: 600 };
const HUGE = { width: 65_536, height: 32_768 };
const CROP = { x: 28_000, y: 14_500, width: 9_106, height: 3_948 };

function engineWith(projection: string, crop: typeof CROP | null, base = HUGE) {
  const engine = new PeEngine({
    onPoseCommit: vi.fn(),
    onGlobalRotationCommit: vi.fn(),
    onCropCommit: vi.fn(),
    onRectHfovCommit: vi.fn(),
    onSettledChange: vi.fn(),
    onSettleFrame: vi.fn(),
    onLiveFrame: vi.fn(),
    onContextLost: vi.fn(),
    onContextRestored: vi.fn(),
  });
  const canvas = document.createElement("canvas");
  Object.defineProperty(canvas, "clientWidth", { value: STAGE.width });
  Object.defineProperty(canvas, "clientHeight", { value: STAGE.height });
  engine.attach(canvas, null);
  const project = {
    images: [],
    editor: {
      projection,
      projection_settings: {
        equirectangular_compression: 0,
        cylindrical_compression: 0,
        mercator_compression: 0,
        vedutismo_compression: 0.25,
      },
      output_width: base.width,
      output_height: base.height,
      rectilinear_hfov_deg: 100,
      global_yaw_deg: 20,
      global_pitch_deg: -6,
      global_roll_deg: 3,
      crop_rect: crop,
    },
  } as unknown as PanobellaProjectV1;
  engine.syncProject({ project } as ProjectStateResponse, null, null);
  return engine;
}

describe("fitRect", () => {
  it("shows the rectangle centred, undistorted and as large as the insets allow", () => {
    const fit = fitRect(STAGE, HUGE, CROP, evenInsets(40));
    const pixelsX = (fit.scaleX * STAGE.width) / HUGE.width;
    const pixelsY = (fit.scaleY * STAGE.height) / HUGE.height;
    expect(pixelsX).toBeCloseTo(pixelsY, 10);
    expect(pixelsX * CROP.width).toBeCloseTo(920, 6);
    expect(fit.centerU * HUGE.width).toBeCloseTo(CROP.x + CROP.width / 2, 6);
    expect(fit.centerV * HUGE.height).toBeCloseTo(CROP.y + CROP.height / 2, 6);
  });

  it("centres in the room that uneven insets leave", () => {
    const insets = { top: 40, right: 60, bottom: 128, left: 60 };
    const fit = fitRect(STAGE, HUGE, CROP, insets);
    const middle = (CROP.y + CROP.height / 2) / HUGE.height;
    const stageY = ((middle - fit.centerV) * fit.scaleY + 0.5) * STAGE.height;
    expect(stageY).toBeCloseTo((40 + (600 - 128)) / 2, 6);
  });

  it("still gives a usable fit on a stage smaller than its insets", () => {
    const fit = fitRect({ width: 50, height: 30 }, HUGE, CROP, evenInsets(40));
    expect(fit.scaleX).toBeGreaterThan(0);
    expect(fit.scaleY).toBeGreaterThan(0);
  });
});

describe("what the stage shows", () => {
  it("never leaves the canvas", () => {
    expect(
      growRect({ x: 0, y: 10, width: 100, height: 50 }, 0.5, { width: 120, height: 80 }),
    ).toEqual({
      x: 0,
      y: 0,
      width: 120,
      height: 80,
    });
  });

  it("shows the photos around the crop, but no more than half of the crop", () => {
    const base = { width: 10_000, height: 5_000 };
    const crop = { x: 4_000, y: 2_000, width: 1_000, height: 400 };
    const near = { x: 3_900, y: 1_950, width: 1_250, height: 500 };
    expect(cropWithSurroundings(crop, near, base)).toEqual(near);
    expect(cropWithSurroundings(crop, { x: 0, y: 0, ...base }, base)).toEqual({
      x: 3_500,
      y: 1_800,
      width: 2_000,
      height: 800,
    });
  });

  it("moves from one fit to another without overshooting", () => {
    const from = fitRect(STAGE, HUGE, CROP, evenInsets(40));
    const to = fitRect(STAGE, HUGE, growRect(CROP, 0.5, HUGE), evenInsets(46));
    expect(sameFit(mixFits(from, to, 0), from)).toBe(true);
    expect(sameFit(mixFits(from, to, 1), to)).toBe(true);
    const half = mixFits(from, to, 0.5);
    expect(half.scaleX).toBeLessThan(from.scaleX);
    expect(half.scaleX).toBeGreaterThan(to.scaleX);
  });
});

describe.each(PROJECTION_DROPDOWN_ORDER)("the stage in %s", (projection) => {
  it("shows a small crop of a 65,536 px canvas and finds the same points again", () => {
    const engine = engineWith(projectionWireValue(projection), CROP);
    engine.setFraming({ show: "crop", insets: evenInsets(40) });
    engine.updateFit();
    const box = engine.cropRectToCanvas(CROP)!;
    expect(box[0] * STAGE.width).toBeCloseTo(40, 6);
    expect(box[2] * STAGE.width).toBeCloseTo(960, 6);

    engine.zoomAt(300, 200, 2.5);
    let checked = 0;
    for (const [x, y] of [
      [120, 260],
      [300, 200],
      [500, 300],
      [870, 340],
    ]) {
      const world = engine.canvasPxToWorld(x, y);
      const uv = world && engine.worldToCanvasUvPublic(world);
      if (!uv) continue;
      checked += 1;
      expect(uv[0] * STAGE.width - 0.5).toBeCloseTo(x, 1);
      expect(uv[1] * STAGE.height - 0.5).toBeCloseTo(y, 1);
    }
    expect(checked).toBeGreaterThan(0);
  });

  it("keeps the place under the pointer when zooming", () => {
    const engine = engineWith(projectionWireValue(projection), CROP);
    engine.setFraming({ show: "crop", insets: evenInsets(40) });
    engine.updateFit();
    const before = engine.viewModel.stageToBaseUv(0.3, 0.4);
    engine.zoomAt(0.3 * STAGE.width - 0.5, 0.4 * STAGE.height - 0.5, 3);
    const after = engine.viewModel.stageToBaseUv(0.3, 0.4);
    expect(after[0]).toBeCloseTo(before[0], 9);
    expect(after[1]).toBeCloseTo(before[1], 9);
  });
});

describe("without framing", () => {
  it("the whole canvas fills the element, as in the Panorama Editor", () => {
    const engine = engineWith("spherical", CROP);
    engine.updateFit();
    expect(engine.viewModel.fit).toBe(WHOLE_BASE);
    expect(engine.cropRectToCanvas(CROP)![0]).toBeCloseTo(CROP.x / HUGE.width, 12);
  });
});
