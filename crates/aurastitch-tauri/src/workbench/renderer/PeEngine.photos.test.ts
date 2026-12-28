/** Photos of the picture window: a click selects, a drag moves the selected. */

import { describe, expect, it, vi } from "vite-plus/test";
import { makeState } from "../../test/appTestHarness";
import { imageCenterWorld } from "./core/Renderer";
import { rotationMatrixFromYawPitchRollDeg } from "./math/rotation";
import { PeEngine } from "./PeEngine";

const W = 1024;
const H = 512;

function stubCanvas(): HTMLCanvasElement {
  const canvas = document.createElement("canvas");
  Object.defineProperty(canvas, "clientWidth", { value: W });
  Object.defineProperty(canvas, "clientHeight", { value: H });
  return canvas;
}

describe("Photos tool", () => {
  const setup = () => {
    const state = makeState([
      { path: "/abs/a.png", enabled: true },
      { path: "/abs/b.png", enabled: true },
    ]);
    const pose = (yaw: number) => ({
      rotation: rotationMatrixFromYawPitchRollDeg(yaw, 0, 3),
      focal_length_px: 1000,
    });
    state.project.camera_solution = { poses: { "0": pose(-20), "1": pose(20) } } as never;
    const pick = vi.fn();
    const moved = vi.fn();
    const engine = new PeEngine({
      onPoseCommit: vi.fn(),
      onGlobalRotationCommit: vi.fn(),
      onCropCommit: vi.fn(),
      onRectHfovCommit: vi.fn(),
      onSamplePick: vi.fn(),
      onSeamStrokeCommit: vi.fn(),
      onSettledChange: vi.fn(),
      onSettleFrame: vi.fn(),
      onLiveFrame: vi.fn(),
      onContextLost: vi.fn(),
      onContextRestored: vi.fn(),
      onPhotoPick: pick,
      onPhotosMoved: moved,
    });
    engine.attach(stubCanvas(), null);
    for (const id of [0, 1]) engine.learnSize(id, 1000, 750);
    engine.syncProject(state, null, null);
    const at = (id: number): [number, number] => {
      const uv = engine.worldToCanvasUvPublic(imageCenterWorld(engine.scene.getImage(id)!))!;
      return [uv[0] * W, uv[1] * H];
    };
    const down = (x: number, y: number, shift = false) =>
      engine.onPointerDown({ button: 0, x, y, shift, tool: "photos" } as never);
    return { engine, pick, moved, at, down };
  };

  it("picks the photo whose middle is nearest, or none", () => {
    const { engine, pick, at, down } = setup();
    for (const id of [0, 1]) {
      down(...at(id));
      engine.onPointerUp();
      expect(pick).toHaveBeenLastCalledWith(id, false);
    }
    down(4, 4, true);
    engine.onPointerUp();
    expect(pick).toHaveBeenLastCalledWith(null, true);
  });

  it("moves the selected photos with the pointer and stores them once", () => {
    const { engine, pick, moved, at, down } = setup();
    engine.selectPhotos(new Set([0, 1]));
    const [x, y] = at(0);
    down(x, y);
    engine.onPointerMove(x + 30, y + 12);
    engine.onPointerMove(x + 60, y + 20);
    expect(at(0)[0]).toBeCloseTo(x + 60, 0);
    expect(at(0)[1]).toBeCloseTo(y + 20, 0);
    expect(moved).not.toHaveBeenCalled();
    engine.onPointerUp();
    expect(pick).not.toHaveBeenCalled();
    expect(moved).toHaveBeenCalledTimes(1);
    const [first, second] = moved.mock.calls[0][0];
    expect(first.angles[2]).toBeCloseTo(3);
    expect(second.angles[0] - first.angles[0]).toBeCloseTo(40);
  });

  it("moves the view when the drag starts on a photo that is not selected", () => {
    const { engine, moved, at, down } = setup();
    const [x, y] = at(0);
    engine.viewModel.zoom = 2;
    down(x, y);
    engine.onPointerMove(x + 40, y);
    engine.onPointerUp();
    expect(moved).not.toHaveBeenCalled();
    expect(engine.photoAngles(0)![0]).toBeCloseTo(-20);
  });
});
