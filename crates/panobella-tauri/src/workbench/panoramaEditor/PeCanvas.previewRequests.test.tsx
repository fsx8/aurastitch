import { act, render } from "@testing-library/react";
import React from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { makeState } from "../../test/appTestHarness";
import { resetRendererCapabilityCache } from "../renderer/capability";
import { PeCanvas, type PeCanvasProps } from "./PeCanvas";
const mocks = vi.hoisted(() => ({ fetch: vi.fn(), revoke: vi.fn(), spec: vi.fn() }));
vi.mock("../../runtime", async (original) => ({
  ...(await original<typeof import("../../runtime")>()),
  appPreviewImage: mocks.fetch,
  revokePreviewUrl: mocks.revoke,
}));
vi.mock("./photometricPreview", async (original) => ({
  ...(await original<typeof import("./photometricPreview")>()),
  computeStageSpec: mocks.spec,
}));
function deferred() {
  let resolve!: (frame: { url: string; width: number; height: number }) => void;
  const promise = new Promise<{ url: string; width: number; height: number }>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}
function props(): PeCanvasProps {
  return {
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
}
const tick = async () => {
  await act(async () => {
    vi.advanceTimersByTime(250);
  });
};
beforeEach(() => {
  vi.useFakeTimers();
  resetRendererCapabilityCache();
  mocks.fetch.mockReset();
  mocks.revoke.mockReset();
  mocks.spec.mockReset();
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
describe("PE preview request ownership", () => {
  it("coalesces requests and discards obsolete results without settling early", async () => {
    const first = deferred();
    const latest = deferred();
    mocks.fetch.mockReturnValueOnce(first.promise).mockReturnValueOnce(latest.promise);
    const p = props();
    const view = render(<PeCanvas {...p} />);
    await tick();
    expect(mocks.fetch).toHaveBeenCalledTimes(1);
    view.rerender(<PeCanvas {...p} settleRequestToken={1} />);
    await tick();
    view.rerender(<PeCanvas {...p} settleRequestToken={2} />);
    await tick();
    expect(mocks.fetch).toHaveBeenCalledTimes(1);
    await act(async () => {
      first.resolve({ url: "blob:old", width: 1, height: 1 });
    });
    expect(mocks.revoke).toHaveBeenCalledWith("blob:old");
    expect(p.onSettleFrameSettled).not.toHaveBeenCalled();
    expect(mocks.fetch).toHaveBeenCalledTimes(2);
    await act(async () => {
      latest.resolve({ url: "blob:new", width: 1, height: 1 });
    });
    expect(view.getByTestId("pe-compat-frame").getAttribute("src")).toBe("blob:new");
    expect(p.onSettleFrameSettled).toHaveBeenCalledTimes(1);
    view.unmount();
  });
  it("does not render again when only the solved gains and seam change", async () => {
    mocks.fetch.mockResolvedValue({ url: "blob:a", width: 1, height: 1 });
    const p = props();
    const view = render(<PeCanvas {...p} />);
    await tick();
    view.rerender(<PeCanvas {...p} extras={{ gains: { "0": [2, 2, 2] }, seam: null }} />);
    await tick();
    expect(mocks.fetch).toHaveBeenCalledTimes(1);
    view.unmount();
  });

  it("revokes a late frame after unmount without notifying the session", async () => {
    const first = deferred();
    mocks.fetch.mockReturnValue(first.promise);
    const p = props();
    const view = render(<PeCanvas {...p} />);
    await tick();
    view.unmount();
    await act(async () => {
      first.resolve({ url: "blob:late", width: 1, height: 1 });
    });
    expect(mocks.revoke).toHaveBeenCalledWith("blob:late");
    expect(p.onSettleFrameSettled).not.toHaveBeenCalled();
  });
  it("snapshots committed photometrics when a request starts", async () => {
    const first = deferred();
    mocks.fetch.mockReturnValue(first.promise);
    const images: Array<{ onload: (() => void) | null }> = [];
    class FakeImage {
      onload: (() => void) | null = null;
      onerror = null;
      naturalWidth = 1;
      naturalHeight = 1;
      src = "";
      constructor() {
        images.push(this);
      }
    }
    vi.stubGlobal("Image", FakeImage);
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(((kind: string) =>
      kind === "2d"
        ? {
            drawImage: vi.fn(),
            getImageData: () => ({ data: new Uint8ClampedArray([100, 100, 100, 255]) }),
            putImageData: vi.fn(),
          }
        : null) as typeof HTMLCanvasElement.prototype.getContext);
    const p = props();
    p.projectState!.project.photometric.wb_kelvin = 4000;
    const view = render(<PeCanvas {...p} />);
    await tick();
    await act(async () => {
      first.resolve({ url: "blob:first", width: 1, height: 1 });
    });
    // Simulate a committed state update arriving while decode is pending.
    // Keeping the project identity stable isolates the decode-time snapshot.
    p.projectState!.project.photometric.wb_kelvin = 6500;
    view.rerender(<PeCanvas {...p} exposureScale={2} />);
    await act(async () => {
      images[0].onload?.();
    });
    const call = mocks.spec.mock.calls.at(-1);
    expect(call?.[0].wb.kelvin).toBe(6500);
    expect(call?.[1].wb.kelvin).toBe(4000);
    view.unmount();
  });
});
