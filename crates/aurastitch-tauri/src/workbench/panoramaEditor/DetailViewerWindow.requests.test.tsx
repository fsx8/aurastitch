import { act, render } from "@testing-library/react";
import React from "react";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";
import type { ProjectStateResponse } from "../../app/types";
import { I18nProvider } from "../../i18n";
import { makeState } from "../../test/appTestHarness";
import { DetailViewerWindow } from "./DetailViewerWindow";

const mocks = vi.hoisted(() => ({
  fetch: vi.fn(),
  revoke: vi.fn(),
  store: {
    projectState: null as ProjectStateResponse | null,
    applyProjectState: vi.fn(),
    setError: vi.fn(),
  },
}));
vi.mock("../../app/store", () => ({
  useAppStore: (selector: (state: typeof mocks.store) => unknown) => selector(mocks.store),
}));
vi.mock("../../runtime", async (original) => ({
  ...(await original<typeof import("../../runtime")>()),
  appPreviewImage: mocks.fetch,
  revokePreviewUrl: mocks.revoke,
}));
function deferred() {
  let resolve!: (frame: { url: string; width: number; height: number }) => void;
  const promise = new Promise<{ url: string; width: number; height: number }>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}
const frame = (url: string) => ({ url, width: 2, height: 1 });
const tick = async () => {
  await act(async () => {
    vi.advanceTimersByTime(250);
  });
};
beforeEach(() => {
  vi.useFakeTimers();
  mocks.fetch.mockReset();
  mocks.revoke.mockReset();
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  mocks.store.projectState = makeState([{ path: "/photo.png", enabled: true }]);
  mocks.fetch.mockImplementation((command: string) =>
    command === "detail_view_render"
      ? Promise.resolve(frame("blob:detail"))
      : new Promise(() => {}),
  );
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("releases virtual-camera frames that arrive after unmount", async () => {
  const pending = deferred();
  mocks.fetch.mockImplementation((command: string) =>
    command === "editor_render_preview" ? pending.promise : Promise.resolve(frame("blob:detail")),
  );
  const view = render(
    <I18nProvider>
      <DetailViewerWindow />
    </I18nProvider>,
  );
  await tick();
  view.unmount();
  await act(async () => {
    pending.resolve(frame("blob:late"));
  });
  expect(mocks.revoke).toHaveBeenCalledWith("blob:late");
});

it("discards an obsolete decode and refreshes the detail frame after edits", async () => {
  const images: Array<{ onload: (() => void) | null }> = [];
  class FakeImage {
    onload: (() => void) | null = null;
    onerror = null;
    naturalWidth = 2;
    naturalHeight = 1;
    src = "";
    constructor() {
      images.push(this);
    }
  }
  vi.stubGlobal("Image", FakeImage);
  const drawImage = vi.fn();
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    drawImage,
    getImageData: () => ({ data: new Uint8ClampedArray(8) }),
    putImageData: vi.fn(),
    fillRect: vi.fn(),
    createImageData: (width: number, height: number) => ({
      data: new Uint8ClampedArray(width * height * 4),
    }),
  } as unknown as CanvasRenderingContext2D);
  mocks.fetch.mockResolvedValue(frame("blob:first"));
  const view = render(
    <I18nProvider>
      <DetailViewerWindow />
    </I18nProvider>,
  );
  await tick();
  expect(images).toHaveLength(1);
  const initialCalls = mocks.fetch.mock.calls.filter(
    ([cmd]) => cmd === "detail_view_render",
  ).length;
  await act(async () => {
    const next = structuredClone(mocks.store.projectState!);
    next.project.photometric.wb_kelvin = 6000;
    mocks.store.projectState = next;
    view.rerender(
      <I18nProvider>
        <DetailViewerWindow />
      </I18nProvider>,
    );
  });
  expect(
    mocks.fetch.mock.calls.filter(([cmd]) => cmd === "detail_view_render").length,
  ).toBeGreaterThan(initialCalls);
  await act(async () => {
    images[0].onload?.();
  });
  expect(drawImage).not.toHaveBeenCalled();
  view.unmount();
});

it("does not reinterpret a cropped spherical panorama as a full sphere", async () => {
  const state = makeState([{ path: "/photo.png", enabled: true }]);
  state.project.editor.crop_rect = { x: 300, y: 400, width: 600, height: 200 };
  mocks.store.projectState = state;
  const view = render(
    <I18nProvider>
      <DetailViewerWindow />
    </I18nProvider>,
  );
  await tick();
  expect(mocks.fetch.mock.calls.some(([cmd]) => cmd === "editor_render_preview")).toBe(false);
  expect(mocks.fetch.mock.calls.some(([cmd]) => cmd === "detail_view_render")).toBe(true);
  view.unmount();
});
