/**
 * Mask-canvas stroke batching (per-stroke undo coalescing port): a pointer
 * drag accumulates dabs locally and commits ONE `mask_draw_brush_stroke` IPC
 * call on pointer-up (previously every pointermove dab was its own IPC call
 * and undo entry). The shift-drag CP-exclusion rect flow is unchanged.
 */

// Mock the runtime seam BEFORE the component module evaluates it.
vi.mock("../../../app/runtime", () => ({
  appInvoke: vi.fn(),
  appPreviewImage: vi.fn(),
  revokePreviewUrl: vi.fn(),
}));

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi, beforeEach } from "vite-plus/test";
import { appInvoke, appPreviewImage } from "../../../app/runtime";
import { MaskCanvas } from "./MaskCanvas";

const invokeMock = appInvoke as unknown as ReturnType<typeof vi.fn>;
const previewMock = appPreviewImage as unknown as ReturnType<typeof vi.fn>;

const PNG_URL = "data:image/png;base64,iVBORw0KGgo=";

function primeMocks() {
  previewMock.mockImplementation((cmd: string) => {
    if (cmd === "load_image_preview") {
      return Promise.resolve({
        url: PNG_URL,
        original_width: 100,
        original_height: 80,
        preview_width: 50,
        preview_height: 40,
      });
    }
    if (cmd === "mask_get_overlay") {
      return Promise.resolve({ url: PNG_URL, width: 100, height: 80 });
    }
    return Promise.reject(new Error(`unexpected preview command ${cmd}`));
  });
  invokeMock.mockResolvedValue({ dirty: true, undo: { undo_len: 1 } });
}

function stubCoordCanvasRect(container: HTMLElement) {
  // The hidden coordinate canvas is the one WITHOUT the stroke-preview test id.
  const canvases = Array.from(container.querySelectorAll("canvas"));
  const coord = canvases.find((c) => c.getAttribute("data-testid") !== "mask-stroke-preview");
  expect(coord, "coordinate canvas present").toBeTruthy();
  Object.defineProperty(coord!, "getBoundingClientRect", {
    configurable: true,
    value: () => ({ left: 0, top: 0, width: 50, height: 40 }),
  });
  return coord!;
}

function renderCanvas(overrides: Partial<Parameters<typeof MaskCanvas>[0]> = {}) {
  const onUpdateState = vi.fn();
  const onError = vi.fn();
  const canvas = (props: typeof overrides) => (
    <MaskCanvas
      imageId={0}
      imagePath="/abs/a.png"
      brushSize={4}
      brushHardness={1}
      brushChannel={0}
      brushValue={255}
      opacity={0.5}
      onUpdateState={onUpdateState}
      onError={onError}
      {...overrides}
      {...props}
    />
  );
  const rendered = render(canvas({}));
  return {
    ...rendered,
    onUpdateState,
    onError,
    update: (props: typeof overrides) => rendered.rerender(canvas(props)),
  };
}

describe("MaskCanvas stroke batching", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    previewMock.mockReset();
  });

  it("commits one drag as ONE mask_draw_brush_stroke call on pointer-up", async () => {
    primeMocks();
    const { container, onUpdateState, onError } = renderCanvas();
    const surface = await screen.findByTestId("mask-canvas-surface");
    expect(previewMock.mock.calls.filter(([c]) => c === "mask_get_overlay")).toHaveLength(1);
    stubCoordCanvasRect(container);

    // Preview dims are 50x40 for a 100x80 image: (10,10) -> image (20,20);
    // (20,10) -> (40,20); (20,20) -> (40,40).
    fireEvent.mouseDown(surface, { clientX: 10, clientY: 10, button: 0 });
    fireEvent.mouseMove(surface, { clientX: 20, clientY: 10, buttons: 1 });
    fireEvent.mouseMove(surface, { clientX: 20, clientY: 20, buttons: 1 });
    fireEvent.mouseUp(surface, { clientX: 20, clientY: 20 });

    await waitFor(() => expect(onUpdateState).toHaveBeenCalled());
    expect(invokeMock).toHaveBeenCalledTimes(1);
    expect(invokeMock).toHaveBeenCalledWith("mask_draw_brush_stroke", {
      image_id: 0,
      dabs: [
        ...Array.from({ length: 11 }, (_, i) => ({ x: 20 + 2 * i, y: 20 })),
        ...Array.from({ length: 10 }, (_, i) => ({ x: 40, y: 22 + 2 * i })),
      ],
      radius: 4,
      channel: 0,
      value: 255,
      hardness: 1,
    });
    expect(onError).not.toHaveBeenCalled();
    // The committed stroke refreshes the backend overlay.
    await waitFor(() =>
      expect(previewMock.mock.calls.filter(([c]) => c === "mask_get_overlay")).toHaveLength(2),
    );
  });

  it("never invokes the per-dab mask_draw_brush command", async () => {
    primeMocks();
    const { container } = renderCanvas();
    const surface = await screen.findByTestId("mask-canvas-surface");
    stubCoordCanvasRect(container);

    fireEvent.mouseDown(surface, { clientX: 5, clientY: 5, button: 0 });
    fireEvent.mouseMove(surface, { clientX: 15, clientY: 5, buttons: 1 });
    fireEvent.mouseUp(surface, { clientX: 15, clientY: 5 });
    await waitFor(() => expect(invokeMock).toHaveBeenCalledTimes(1));
    expect(invokeMock.mock.calls.map(([cmd]) => cmd)).toEqual(["mask_draw_brush_stroke"]);
  });

  it("refreshes only the overlay when Undo and Redo change the mask asset", async () => {
    primeMocks();
    const { update } = renderCanvas({ maskAssetPath: "assets/painted.png" });
    await screen.findByTestId("mask-canvas-surface");
    update({ maskAssetPath: null });
    update({ maskAssetPath: "assets/painted.png" });
    expect(previewMock.mock.calls.map(([command]) => command)).toEqual([
      "load_image_preview",
      "mask_get_overlay",
      "mask_get_overlay",
      "mask_get_overlay",
    ]);
    await screen.findByAltText("mask-overlay");
  });

  it("commits a pending stroke when the drag leaves the surface", async () => {
    primeMocks();
    const { container, onUpdateState } = renderCanvas();
    const surface = await screen.findByTestId("mask-canvas-surface");
    stubCoordCanvasRect(container);

    fireEvent.mouseDown(surface, { clientX: 10, clientY: 10, button: 0 });
    fireEvent.mouseMove(surface, { clientX: 30, clientY: 10, buttons: 1 });
    // The mouse button is released outside the element: mouseleave fires.
    fireEvent.mouseLeave(surface);

    await waitFor(() => expect(onUpdateState).toHaveBeenCalled());
    expect(invokeMock).toHaveBeenCalledTimes(1);
    // toImageCoord maps into [0, width-1]: 30/50 * 99 = 59.4 -> 59.
    expect(invokeMock).toHaveBeenCalledWith(
      "mask_draw_brush_stroke",
      expect.objectContaining({
        dabs: Array.from({ length: 21 }, (_, i) => ({ x: Math.round(20 + (39 * i) / 20), y: 20 })),
      }),
    );
  });

  it("an up without a drag commits nothing", async () => {
    primeMocks();
    const { container } = renderCanvas();
    const surface = await screen.findByTestId("mask-canvas-surface");
    stubCoordCanvasRect(container);

    fireEvent.mouseUp(surface, { clientX: 10, clientY: 10 });
    // Let any stray promises settle.
    await Promise.resolve();
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("uses fill rather than painting when tapped in fill mode", async () => {
    primeMocks();
    const onFill = vi.fn();
    const { container } = renderCanvas({ fillMode: true, onFill });
    const surface = await screen.findByTestId("mask-canvas-surface");
    stubCoordCanvasRect(container);
    fireEvent.touchStart(surface, { touches: [{ clientX: 10, clientY: 10 }] });
    fireEvent.touchMove(surface, { touches: [{ clientX: 20, clientY: 10 }] });
    fireEvent.touchEnd(surface, { touches: [] });
    expect(onFill).toHaveBeenCalledTimes(1);
    expect(onFill).toHaveBeenCalledWith(20, 20);
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("previews the first control-point exclusion rectangle while dragging", async () => {
    primeMocks();
    const { container } = renderCanvas();
    const surface = await screen.findByTestId("mask-canvas-surface");
    stubCoordCanvasRect(container);
    expect(screen.queryByLabelText("cp-exclusion-overlay")).toBeNull();
    fireEvent.mouseDown(surface, { clientX: 10, clientY: 10, button: 0, shiftKey: true });
    fireEvent.mouseMove(surface, { clientX: 20, clientY: 20, buttons: 1, shiftKey: true });
    expect(screen.getByLabelText("cp-exclusion-overlay").querySelector("rect")).toHaveAttribute(
      "width",
      "21",
    );
  });

  it("brush failures surface on onError and still clear the pending stroke", async () => {
    primeMocks();
    invokeMock.mockRejectedValue(new Error("stroke too long"));
    const { container, onError } = renderCanvas();
    const surface = await screen.findByTestId("mask-canvas-surface");
    stubCoordCanvasRect(container);

    fireEvent.mouseDown(surface, { clientX: 10, clientY: 10, button: 0 });
    fireEvent.mouseUp(surface, { clientX: 10, clientY: 10 });

    await waitFor(() => expect(onError).toHaveBeenCalled());
    expect(String(onError.mock.calls[0][0])).toContain("stroke too long");
    // The next drag starts fresh and commits again (the stroke ref cleared).
    invokeMock.mockResolvedValue({ dirty: true, undo: { undo_len: 1 } });
    fireEvent.mouseDown(surface, { clientX: 10, clientY: 10, button: 0 });
    fireEvent.mouseUp(surface, { clientX: 10, clientY: 10 });
    await waitFor(() => expect(invokeMock).toHaveBeenCalledTimes(2));
  });
});
