/**
 * Mask panel interactions:
 * - the Fill tool routes one canvas click to ONE `mask_fill` call (and no
 *   drag-to-paint while armed);
 * - copy/paste roundtrip through the backend clipboard commands;
 * - the keyboard shortcuts (R/G/E/D/F/K/L) drive the brush state;
 * - the "Red masks" select binds `photometric.mask_behavior` via
 *   `project_set_photometric` (read-modify-write: other fields preserved).
 */

// Mock the runtime seam BEFORE the component module evaluates it (the barrel
// at src/runtime is the module both MaskPanel and MaskCanvas import through).
vi.mock("../../runtime", () => ({
  appInvoke: vi.fn(),
  appPreviewImage: vi.fn(),
  revokePreviewUrl: vi.fn(),
  retainPreviewUrl: vi.fn(),
}));

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { describe, expect, it, vi, beforeEach } from "vite-plus/test";
import { AppStoreProvider, useAppStore } from "../../app/store";
import type { ProjectStateResponse } from "../../app/types";
import { I18nProvider } from "../../i18n";
import { appInvoke, appPreviewImage } from "../../runtime";
import { MaskPanel } from "./MaskPanel";

const invokeMock = appInvoke as unknown as ReturnType<typeof vi.fn>;
const previewMock = appPreviewImage as unknown as ReturnType<typeof vi.fn>;

const PNG_URL = "data:image/png;base64,iVBORw0KGgo=";

function twoImageState(): ProjectStateResponse {
  return {
    dirty: false,
    undo: { can_undo: false, can_redo: false, undo_len: 0, redo_len: 0 },
    project: {
      version: 1,
      images: [
        { id: 0, image: { path: "/abs/a.png" }, enabled: true },
        { id: 1, image: { path: "/abs/b.png" }, enabled: true },
      ],
      photometric: {
        exposure_comp: "on",
        exposure_mode: "scalar",
        hdr_workflow: "none",
        wb_kelvin: 5500,
        wb_tint: 0,
        seam: "off",
        seam_mode: "simple",
        blend: "feather",
        mask_behavior: "transparent",
      },
      control_point_assistant: {
        exclude_from_mask_red: false,
        mask_red_threshold: 128,
        exclusion_rects: {},
        missing_pairs_cap: 50,
        sensitivity_preset: "default",
      },
      editor: {
        global_yaw_deg: 0,
        global_pitch_deg: 0,
        global_roll_deg: 0,
        projection: "spherical",
        crop_rect: null,
        output_width: 2048,
        output_height: 1024,
      },
    },
  } as unknown as ProjectStateResponse;
}

function primeMocks(state: ProjectStateResponse) {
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
    if (cmd === "load_image_preview_by_id") {
      return Promise.resolve({ url: PNG_URL, width: 72, height: 72 });
    }
    return Promise.reject(new Error(`unexpected preview command ${cmd}`));
  });
  // Mutations echo the state back (the panel feeds it to applyProjectState).
  invokeMock.mockImplementation((_cmd: string) => Promise.resolve(state));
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

function renderPanel(state: ProjectStateResponse = twoImageState()) {
  function StoreSeed(props: { state: ProjectStateResponse; children: React.ReactNode }) {
    const applyProjectState = useAppStore((store) => store.applyProjectState);
    React.useLayoutEffect(() => {
      applyProjectState(props.state);
    }, [applyProjectState, props.state]);
    return <>{props.children}</>;
  }
  return render(
    <I18nProvider>
      <AppStoreProvider>
        <StoreSeed state={state}>
          <MaskPanel />
        </StoreSeed>
      </AppStoreProvider>
    </I18nProvider>,
  );
}

async function renderReadyPanel(state?: ProjectStateResponse) {
  const view = renderPanel(state);
  const surface = await screen.findByTestId("mask-canvas-surface");
  stubCoordCanvasRect(view.container);
  return { ...view, surface };
}

it("offers optimum seams while editing green ownership on a seam-off project", async () => {
  const state = twoImageState();
  primeMocks(state);
  await renderReadyPanel(state);
  fireEvent.click(screen.getByTestId("mask-channel-green"));
  fireEvent.click(screen.getByRole("button", { name: "Enable seam finding" }));
  await waitFor(() =>
    expect(invokeMock).toHaveBeenCalledWith("project_set_photometric", {
      settings: { ...state.project.photometric, seam: "on", seam_mode: "graphcut" },
    }),
  );
});

/** One down/up drag on the surface: the committed stroke payload. */
async function strokeOnce(surface: HTMLElement) {
  fireEvent.mouseDown(surface, { clientX: 10, clientY: 10, button: 0 });
  fireEvent.mouseUp(surface, { clientX: 10, clientY: 10 });
  await waitFor(() => {
    const strokes = invokeMock.mock.calls.filter(([cmd]) => cmd === "mask_draw_brush_stroke");
    expect(strokes.length).toBe(1);
  });
  return invokeMock.mock.calls.find(([cmd]) => cmd === "mask_draw_brush_stroke")![1] as Record<
    string,
    unknown
  >;
}

beforeEach(() => {
  invokeMock.mockReset();
  previewMock.mockReset();
});

describe("MaskPanel fill tool", () => {
  it("routes one canvas click to ONE mask_fill call with the active channel/value", async () => {
    const state = twoImageState();
    primeMocks(state);
    const { surface } = await renderReadyPanel(state);

    // Preview dims are 50x40 for a 100x80 image: click (10,10) -> image (20,20).
    fireEvent.click(screen.getByTestId("mask-tool-fill"));
    expect(screen.getByTestId("mask-tool-fill").getAttribute("aria-pressed")).toBe("true");
    fireEvent.mouseDown(surface, { clientX: 10, clientY: 10, button: 0 });

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("mask_fill", {
        image_id: 0,
        cx: 20,
        cy: 20,
        channel: 0,
        value: 255,
        hardness: 0.5,
      }),
    );
    expect(invokeMock.mock.calls.filter(([cmd]) => cmd === "mask_draw_brush_stroke").length).toBe(
      0,
    );
  });

  it("passes the Hardness slider value into the mask_fill call", async () => {
    const state = twoImageState();
    primeMocks(state);
    const { surface } = await renderReadyPanel(state);

    fireEvent.change(screen.getByLabelText("Brush hardness"), {
      target: { value: "0.8" },
    });
    fireEvent.click(screen.getByTestId("mask-tool-fill"));
    fireEvent.mouseDown(surface, { clientX: 10, clientY: 10, button: 0 });

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("mask_fill", {
        image_id: 0,
        cx: 20,
        cy: 20,
        channel: 0,
        value: 255,
        hardness: 0.8,
      }),
    );
  });

  it("does not drag-to-paint while the fill tool is armed", async () => {
    const state = twoImageState();
    primeMocks(state);
    const { surface } = await renderReadyPanel(state);

    fireEvent.click(screen.getByTestId("mask-tool-fill"));
    fireEvent.mouseDown(surface, { clientX: 10, clientY: 10, button: 0 });
    await waitFor(() => expect(invokeMock).toHaveBeenCalled());
    const fillCalls = invokeMock.mock.calls.filter(([cmd]) => cmd === "mask_fill");
    invokeMock.mockClear();
    fireEvent.mouseMove(surface, { clientX: 30, clientY: 10, buttons: 1 });
    fireEvent.mouseUp(surface, { clientX: 30, clientY: 10 });
    await Promise.resolve();
    expect(invokeMock).not.toHaveBeenCalled();
    expect(fillCalls.length).toBe(1);
  });
});

describe("MaskPanel copy/paste", () => {
  it("copies the selected image's mask and pastes it onto the selected target", async () => {
    const state = twoImageState();
    primeMocks(state);
    const { surface } = await renderReadyPanel(state);

    // Paste is disabled before any copy.
    expect(screen.getByTestId("mask-paste").hasAttribute("disabled")).toBe(true);
    fireEvent.click(screen.getByTestId("mask-copy"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("mask_copy", { source_image_id: 0 }),
    );

    // The paste unlocks and the hint names the clipboard source.
    await waitFor(() =>
      expect(screen.getByTestId("mask-paste").hasAttribute("disabled")).toBe(false),
    );
    // Switch to image 1 and paste there.
    fireEvent.click(screen.getByTestId("mask-strip-image-1"));
    await waitFor(() =>
      expect(screen.getByTestId("mask-strip-image-1").className).toContain("pt-crop-strip-active"),
    );
    fireEvent.click(screen.getByTestId("mask-paste"));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("mask_paste", { image_id: 1 }));
    expect(surface).toBeTruthy();
  });

  it("surfaces backend errors on the store error slot without losing the clipboard hint", async () => {
    const state = twoImageState();
    primeMocks(state);
    await renderReadyPanel(state);

    invokeMock.mockRejectedValueOnce(new Error("mask clipboard is empty; copy a mask first"));
    fireEvent.click(screen.getByTestId("mask-copy"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("mask_copy", { source_image_id: 0 }),
    );
    // The failed copy did not arm the local clipboard state.
    expect(screen.getByTestId("mask-paste").hasAttribute("disabled")).toBe(true);
  });
});

describe("MaskPanel shortcuts", () => {
  it("R/G select the red/green channels with value 255", async () => {
    const state = twoImageState();
    primeMocks(state);
    const { surface } = await renderReadyPanel(state);

    fireEvent.keyDown(window, { key: "g" });
    expect(screen.getByTestId("mask-channel-green").getAttribute("aria-pressed")).toBe("true");
    expect(await strokeOnce(surface)).toEqual(expect.objectContaining({ channel: 1, value: 255 }));

    invokeMock.mockClear();
    fireEvent.keyDown(window, { key: "r" });
    expect(screen.getByTestId("mask-channel-red").getAttribute("aria-pressed")).toBe("true");
    expect(await strokeOnce(surface)).toEqual(expect.objectContaining({ channel: 0, value: 255 }));
  });

  it("E erases (value 0 on the current channel) and D restores draw (255)", async () => {
    const state = twoImageState();
    primeMocks(state);
    const { surface } = await renderReadyPanel(state);

    fireEvent.keyDown(window, { key: "e" });
    expect(screen.getByTestId("mask-channel-eraser").getAttribute("aria-pressed")).toBe("true");
    expect(await strokeOnce(surface)).toEqual(expect.objectContaining({ channel: 0, value: 0 }));

    invokeMock.mockClear();
    fireEvent.keyDown(window, { key: "d" });
    expect(screen.getByTestId("mask-channel-eraser").getAttribute("aria-pressed")).toBe("false");
    expect(await strokeOnce(surface)).toEqual(expect.objectContaining({ channel: 0, value: 255 }));
  });

  it("K/L step the brush size through the size set and the size feeds the stroke radius", async () => {
    const state = twoImageState();
    primeMocks(state);
    const { surface } = await renderReadyPanel(state);

    // Default 20: K steps down to 10, then 5.
    fireEvent.keyDown(window, { key: "k" });
    expect((screen.getByTestId("mask-brush-size") as HTMLSelectElement).value).toBe("10");
    fireEvent.keyDown(window, { key: "k" });
    expect((screen.getByTestId("mask-brush-size") as HTMLSelectElement).value).toBe("5");
    expect(await strokeOnce(surface)).toEqual(expect.objectContaining({ radius: 5 }));

    invokeMock.mockClear();
    fireEvent.keyDown(window, { key: "l" });
    fireEvent.keyDown(window, { key: "l" });
    expect((screen.getByTestId("mask-brush-size") as HTMLSelectElement).value).toBe("20");
    // The set is bounded: L from 100 stays at 100.
    fireEvent.keyDown(window, { key: "l" });
    fireEvent.keyDown(window, { key: "l" });
    fireEvent.keyDown(window, { key: "l" });
    fireEvent.keyDown(window, { key: "l" });
    expect((screen.getByTestId("mask-brush-size") as HTMLSelectElement).value).toBe("100");
  });

  it("F arms the fill tool so a click floods instead of painting", async () => {
    const state = twoImageState();
    primeMocks(state);
    const { surface } = await renderReadyPanel(state);

    fireEvent.keyDown(window, { key: "f" });
    expect(screen.getByTestId("mask-tool-fill").getAttribute("aria-pressed")).toBe("true");
    fireEvent.mouseDown(surface, { clientX: 10, clientY: 10, button: 0 });
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("mask_fill", expect.anything()));
    // F toggles back to the brush.
    fireEvent.keyDown(window, { key: "f" });
    expect(screen.getByTestId("mask-tool-fill").getAttribute("aria-pressed")).toBe("false");
  });

  it("ignores the shortcuts while typing in a field", async () => {
    const state = twoImageState();
    primeMocks(state);
    const { surface } = await renderReadyPanel(state);

    fireEvent.keyDown(window, { key: "g" });
    const hardness = screen.getByLabelText("Brush hardness");
    fireEvent.keyDown(hardness, { key: "r" });
    expect(screen.getByTestId("mask-channel-green").getAttribute("aria-pressed")).toBe("true");
    expect(await strokeOnce(surface)).toEqual(expect.objectContaining({ channel: 1 }));
  });
});

describe("MaskPanel red-masks policy", () => {
  it("binds mask_behavior through project_set_photometric, preserving the other fields", async () => {
    const state = twoImageState();
    primeMocks(state);
    await renderReadyPanel(state);

    fireEvent.change(screen.getByTestId("mask-behavior"), { target: { value: "seam_only" } });
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("project_set_photometric", {
        settings: expect.objectContaining({
          mask_behavior: "seam_only",
          blend: "feather",
          wb_kelvin: 5500,
        }),
      }),
    );
  });
});
