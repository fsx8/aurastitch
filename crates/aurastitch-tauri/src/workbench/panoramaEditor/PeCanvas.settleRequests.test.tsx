import { act, render } from "@testing-library/react";
import React from "react";
import { afterEach, expect, it, vi } from "vite-plus/test";
import { makeState } from "../../test/appTestHarness";
import { PeCanvas, type PeCanvasProps } from "./PeCanvas";
const mock = vi.hoisted(() => ({
  fetch: vi.fn(),
  revoke: vi.fn(),
  mode: "webgl2" as "webgl2" | "compat",
  callbacks: null as null | {
    onLiveFrame: () => void;
    onSettleFrame: () => void;
    onContextRestored: () => void;
  },
}));
vi.mock("../../runtime", async (original) => ({
  ...(await original<typeof import("../../runtime")>()),
  appPreviewImage: mock.fetch,
  revokePreviewUrl: mock.revoke,
}));
vi.mock("../renderer/capability", () => ({ probeRendererCapability: () => ({ mode: mock.mode }) }));
vi.mock("../renderer/PeEngine", () => ({
  PeEngine: class {
    engineFrameFits = true;
    setFraming() {}
    viewModel = { isIdentity: true, panU: 0, panV: 0, zoom: 1, rollDeg: 0 };
    renderer = null;
    scene = { seamLabels: null };
    activeSeamStroke = null;
    constructor(callbacks: typeof mock.callbacks) {
      mock.callbacks = callbacks;
    }
    attach() {}
    dispose() {}
    syncProject() {}
    setDisplayMode() {}
    setExposureScale() {}
    setTool() {}
  },
}));
function deferred() {
  let resolve!: (f: { url: string; width: number; height: number }) => void;
  const promise = new Promise<{ url: string; width: number; height: number }>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  mock.mode = "webgl2";
});
it("does not install a settle frame overtaken by a live gesture or clear its successor", async () => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((() => ({
    isContextLost: () => false,
  })) as unknown as typeof HTMLCanvasElement.prototype.getContext);
  const one = deferred(),
    two = deferred();
  mock.fetch.mockReset().mockReturnValueOnce(one.promise).mockReturnValueOnce(two.promise);
  mock.revoke.mockReset();
  const p: PeCanvasProps = {
    projectState: makeState([{ path: "/a.png", enabled: true }]),
    extras: null,
    displayMode: "warped",
    exposureScale: 1,
    hiddenImageIds: null,
    tool: "pan",
    cropEditable: false,
    overlay: {
      showGrid: true,
      gridDensity: 3,
      showHorizon: true,
      showMarkers: true,
      showOutlines: true,
      showCropRect: true,
      lineMode: "none",
      showControlPoints: true,
    },
    onPoseCommit: vi.fn(),
    onGlobalRotationCommit: vi.fn(),
    onCropCommit: vi.fn(),
    onRectHfovCommit: vi.fn(),
    onSettleFrameSettled: vi.fn(),
  };
  const view = render(<PeCanvas {...p} settleRequestToken={1} />);
  expect(mock.fetch).toHaveBeenCalledTimes(1);
  act(() => {
    mock.callbacks!.onLiveFrame();
    mock.callbacks!.onSettleFrame();
  });
  await act(async () => {
    one.resolve({ url: "blob:old", width: 1, height: 1 });
  });
  expect(mock.revoke).toHaveBeenCalledWith("blob:old");
  expect(p.onSettleFrameSettled).not.toHaveBeenCalled();
  expect(mock.fetch).toHaveBeenCalledTimes(2);
  await act(async () => {
    two.resolve({ url: "blob:new", width: 1, height: 1 });
  });
  expect(
    view.container.querySelector<HTMLElement>(".pe-settle-frame")!.style.backgroundImage,
  ).toContain("blob:new");
  expect(p.onSettleFrameSettled).toHaveBeenCalledTimes(1);
  view.unmount();
});

it("does not let a stale compat debounce replace a queued restored-WebGL frame", async () => {
  vi.useFakeTimers();
  mock.mode = "compat";
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  const one = deferred(),
    two = deferred();
  mock.fetch.mockReset().mockReturnValueOnce(one.promise).mockReturnValueOnce(two.promise);
  mock.revoke.mockReset();
  const p: PeCanvasProps = {
    projectState: makeState([{ path: "/a.png", enabled: true }]),
    extras: null,
    displayMode: "warped",
    exposureScale: 1,
    hiddenImageIds: null,
    tool: "pan",
    cropEditable: false,
    overlay: {
      showGrid: true,
      gridDensity: 3,
      showHorizon: true,
      showMarkers: true,
      showOutlines: true,
      showCropRect: true,
      lineMode: "none",
      showControlPoints: true,
    },
    onPoseCommit: vi.fn(),
    onGlobalRotationCommit: vi.fn(),
    onCropCommit: vi.fn(),
    onRectHfovCommit: vi.fn(),
    onSettleFrameSettled: vi.fn(),
  };
  const view = render(<PeCanvas {...p} />);
  await act(async () => {
    vi.advanceTimersByTime(250);
  });
  expect(mock.fetch).toHaveBeenCalledTimes(1);
  view.rerender(<PeCanvas {...p} settleRequestToken={1} />);
  act(() => {
    mock.callbacks!.onContextRestored();
  });
  view.rerender(<PeCanvas {...p} settleRequestToken={2} />);
  await act(async () => {
    vi.advanceTimersByTime(250);
  });
  await act(async () => {
    one.resolve({ url: "blob:old", width: 1, height: 1 });
  });
  expect(mock.fetch).toHaveBeenCalledTimes(2);
  expect(p.onSettleFrameSettled).not.toHaveBeenCalled();
  await act(async () => {
    two.resolve({ url: "blob:new", width: 1, height: 1 });
  });
  expect(
    view.container.querySelector<HTMLElement>(".pe-settle-frame")!.style.backgroundImage,
  ).toContain("blob:new");
  expect(p.onSettleFrameSettled).toHaveBeenCalledTimes(1);
  view.unmount();
});
