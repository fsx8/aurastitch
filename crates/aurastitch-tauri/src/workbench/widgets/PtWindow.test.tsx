import { fireEvent, render, screen } from "@testing-library/react";
import React from "react";
import { describe, expect, it, vi } from "vite-plus/test";
import {
  closePtWindow,
  focusPtWindow,
  movePtWindow,
  openPtWindow,
  resizePtWindow,
  togglePtWindow,
  DEFAULT_PT_WINDOWS,
} from "../shell/windowsSlice";
import { PtWindow } from "./PtWindow";

function renderWindow(overrides: Partial<Parameters<typeof PtWindow>[0]> = {}) {
  const onFocus = vi.fn();
  const onClose = vi.fn();
  const onMove = vi.fn();
  const onResize = vi.fn();
  render(
    <PtWindow
      id="panorama_editor"
      title="Panorama Editor"
      frame={{ open: true, x: 40, y: 30, width: 400, height: 300, z: 2 }}
      topZ={5}
      onFocus={onFocus}
      onClose={onClose}
      onMove={onMove}
      onResize={onResize}
    >
      <div>body</div>
    </PtWindow>,
  );
  return { onFocus, onClose, onMove, onResize };
}

describe("PtWindow", () => {
  it("renders as a labelled dialog with close affordance", () => {
    renderWindow();
    expect(screen.getByRole("dialog", { name: "Panorama Editor" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Close Panorama Editor" })).toBeInTheDocument();
  });

  it("drags by the title bar and reports the new position", () => {
    const { onMove, onFocus } = renderWindow();
    const titlebar = screen.getByTestId("pt-window-titlebar-panorama_editor");

    fireEvent.mouseDown(titlebar, { button: 0, clientX: 100, clientY: 100 });
    fireEvent.mouseMove(window, { clientX: 140, clientY: 90 });
    fireEvent.mouseUp(window);

    expect(onFocus).toHaveBeenCalled();
    expect(onMove).toHaveBeenLastCalledWith(80, 20);
  });

  it("resizes from the corner handle with minimum sizes", () => {
    const { onResize } = renderWindow();
    const handle = screen.getByTestId("pt-window-resize-panorama_editor");

    fireEvent.mouseDown(handle, { button: 0, clientX: 0, clientY: 0 });
    fireEvent.mouseMove(window, { clientX: 50, clientY: 40 });
    fireEvent.mouseMove(window, { clientX: -1000, clientY: -1000 });
    fireEvent.mouseUp(window);

    expect(onResize).toHaveBeenLastCalledWith(240, 140);
  });

  it("closes from the title-bar glyph without triggering a drag", () => {
    const { onClose, onMove } = renderWindow();
    const close = screen.getByRole("button", { name: "Close Panorama Editor" });

    fireEvent.mouseDown(close);
    fireEvent.click(close);
    fireEvent.mouseUp(window);

    expect(onClose).toHaveBeenCalledTimes(1);
    expect(onMove).not.toHaveBeenCalled();
  });
});

describe("windowsSlice reducers", () => {
  it("open assigns the top z and toggle flips open", () => {
    const opened = openPtWindow(DEFAULT_PT_WINDOWS, "panorama_editor");
    expect(opened.panorama_editor.open).toBe(true);
    expect(opened.panorama_editor.z).toBe(3);

    expect(togglePtWindow(opened, "panorama_editor").panorama_editor.open).toBe(false);
    expect(togglePtWindow(DEFAULT_PT_WINDOWS, "detail_viewer").detail_viewer.open).toBe(true);
  });

  it("focus raises the focused window above the others", () => {
    let windows = openPtWindow(DEFAULT_PT_WINDOWS, "panorama_editor");
    windows = openPtWindow(windows, "detail_viewer");
    windows = focusPtWindow(windows, "panorama_editor");
    expect(windows.panorama_editor.z).toBeGreaterThan(windows.detail_viewer.z);
    // Focusing an already-top window is a no-op.
    expect(focusPtWindow(windows, "panorama_editor")).toBe(windows);
  });

  it("move keeps coordinates finite; resize clamps to minimums", () => {
    let windows = movePtWindow(DEFAULT_PT_WINDOWS, "detail_viewer", 12.4, -3.6);
    expect(windows.detail_viewer.x).toBe(12);
    expect(windows.detail_viewer.y).toBe(-4);

    windows = resizePtWindow(windows, "detail_viewer", 10, 10);
    expect(windows.detail_viewer.width).toBe(240);
    expect(windows.detail_viewer.height).toBe(140);
  });

  it("close only flips the open flag and keeps geometry", () => {
    const opened = openPtWindow(DEFAULT_PT_WINDOWS, "panorama_editor");
    const closed = closePtWindow(opened, "panorama_editor");
    expect(closed.panorama_editor.open).toBe(false);
    expect(closed.panorama_editor.x).toBe(opened.panorama_editor.x);
    expect(closed.panorama_editor.z).toBe(opened.panorama_editor.z);
  });
});
