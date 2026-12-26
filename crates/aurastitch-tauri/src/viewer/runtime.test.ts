import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { AuraStitchViewer } from "../../../aurastitch-cli/assets/web_viewer/viewer.js";

const Viewer = (AuraStitchViewer as any).__test.Viewer as new (
  opts: Record<string, unknown>,
) => any;
const resolveInitialView = (AuraStitchViewer as any).__test.resolveInitialView as (
  tourEntry: Record<string, unknown> | null,
  cfg: Record<string, unknown> | null,
  fallback?: Record<string, unknown> | null,
) => Record<string, unknown> | null;

function makeViewer() {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const viewer = new Viewer({ container });
  return { viewer, container };
}

function dispatchPointer(target: EventTarget, type: string, clientX: number, clientY: number) {
  const event = new Event(type);
  Object.defineProperty(event, "clientX", { value: clientX });
  Object.defineProperty(event, "clientY", { value: clientY });
  target.dispatchEvent(event);
}

function dispatchTouchMove(
  target: EventTarget,
  touches: Array<{ clientX: number; clientY: number }>,
) {
  const event = new Event("touchmove");
  Object.defineProperty(event, "touches", { value: touches });
  target.dispatchEvent(event);
}

describe("AuraStitch viewer runtime", () => {
  beforeEach(() => {
    document.body.innerHTML = "";
    vi.restoreAllMocks();
  });

  it("uses metadata heading pitch and roll for initial view", () => {
    expect(
      resolveInitialView(null, { metadata: { heading_deg: 90, pitch_deg: 4, roll_deg: -2 } }, null),
    ).toEqual({ yaw_deg: 90, pitch_deg: 4, roll_deg: -2, fov_deg: 75 });
  });

  it("reset restores metadata-derived orientation", () => {
    const { viewer } = makeViewer();
    viewer.curSceneCfg = { metadata: { heading_deg: 45, pitch_deg: -6, roll_deg: 12 }, scene: {} };
    viewer.setupInteraction();
    viewer.setViewDeg({ yaw_deg: 0, pitch_deg: 0, roll_deg: 0, fov_deg: 60 });

    viewer.btnReset.click();

    const resetView = viewer.getViewDeg();
    expect(resetView.yaw_deg).toBeCloseTo(45, 6);
    expect(resetView.pitch_deg).toBeCloseTo(-6, 6);
    expect(resetView.roll_deg).toBeCloseTo(12, 6);
    expect(resetView.fov_deg).toBeCloseTo(75, 6);
    viewer.destroy();
  });

  it("fullscreen button requests fullscreen", async () => {
    const { viewer } = makeViewer();
    const requestFullscreen = vi.fn().mockResolvedValue(undefined);
    viewer.root.requestFullscreen = requestFullscreen;
    viewer.setupInteraction();

    viewer.btnFs.click();

    await vi.waitFor(() => {
      expect(requestFullscreen).toHaveBeenCalledTimes(1);
    });
    viewer.destroy();
  });

  it("pointer drag and touch pinch update the view", () => {
    const { viewer } = makeViewer();
    viewer.setupInteraction();

    dispatchPointer(viewer.canvas, "pointerdown", 20, 20);
    dispatchPointer(window, "pointermove", 80, 50);
    dispatchPointer(window, "pointerup", 80, 50);

    const afterDrag = viewer.getViewDeg();
    expect(Math.abs(afterDrag.yaw_deg)).toBeGreaterThan(0);
    expect(Math.abs(afterDrag.pitch_deg)).toBeGreaterThan(0);

    const beforePinch = viewer.getViewDeg().fov_deg;
    viewer.lastTouchDist = 200;
    dispatchTouchMove(viewer.canvas, [
      { clientX: 0, clientY: 0 },
      { clientX: 80, clientY: 0 },
    ]);
    expect(viewer.getViewDeg().fov_deg).not.toBe(beforePinch);
    viewer.destroy();
  });
});
