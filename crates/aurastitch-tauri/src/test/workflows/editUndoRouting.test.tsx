/**
 * the app keydown path routes Mod+Z by focus.
 *
 * The command system's global keydown handler must consult
 * `shouldIgnoreGlobalShortcut` BEFORE dispatching: with a focused text field,
 * Mod+Z reaches the webview's own text undo (no `project_undo` IPC); with no
 * focused field it still runs project undo exactly as before.
 */

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: vi.fn(() => ({
    onMoved: vi.fn().mockResolvedValue(() => {}),
    onFocusChanged: vi.fn().mockResolvedValue(() => {}),
    onResized: vi.fn().mockResolvedValue(() => {}),
    onScaleChanged: vi.fn().mockResolvedValue(() => {}),
    onCloseRequested: vi.fn().mockResolvedValue(() => {}),
  })),
}));

import { invoke } from "@tauri-apps/api/core";
import App from "../../App";
import { I18nProvider } from "../../i18n";

const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;

function stateWithUndo() {
  return {
    project_path: null,
    autosave_path: null,
    recovery_available: false,
    dirty: false,
    preferences: { classic_window: true },
    undo: { can_undo: true, can_redo: true, undo_len: 3, redo_len: 0 },
    project: {
      version: 1,
      images: [
        { id: 0, image: { path: "/abs/a.png" }, enabled: true, lens_group_id: null },
        { id: 1, image: { path: "/abs/b.png" }, enabled: true, lens_group_id: null },
      ],
      control_points: null,
      photometric: {
        seam: "on",
        seam_mode: "graphcut",
        blend: "feather",
        exposure_mode: "off",
      },
      editor: {
        global_yaw_deg: 0,
        global_pitch_deg: 0,
        global_roll_deg: 0,
        projection: "spherical",
        projection_settings: {
          equirectangular_compression: 0,
          cylindrical_compression: 0,
          mercator_compression: 0,
          vedutismo_compression: 0,
        },
        crop_rect: null,
        output_width: 2048,
        output_height: 1024,
        rectilinear_hfov_deg: 90,
      },
    },
  };
}

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  // These tests are of the panels: the last start had them.
  localStorage.setItem("aurastitch.pictureWindow", "0");
  invokeMock.mockImplementation((cmd: string) => {
    if (cmd === "project_get") return Promise.resolve(stateWithUndo());
    if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
    if (cmd === "recipes_list_builtin") return Promise.resolve([]);
    if (cmd === "project_list_recovery_points") return Promise.resolve([]);
    if (cmd === "cache_stats")
      return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
    if (cmd === "jobs_list") return Promise.resolve([]);
    if (cmd === "project_undo") return Promise.resolve(stateWithUndo());
    if (cmd === "project_redo") return Promise.resolve(stateWithUndo());
    return Promise.reject(new Error(`unexpected command ${cmd}`));
  });
});

describe("the app keydown path routes Mod+Z by focus", () => {
  it("Mod+Z with a focused text field does NOT run project undo", async () => {
    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );
    await screen.findByRole("heading", { level: 1 });

    const field = document.createElement("input");
    field.setAttribute("type", "text");
    document.body.appendChild(field);
    field.focus();
    try {
      fireEvent.keyDown(window, { key: "z", ctrlKey: true });
      // Let any (wrongly) dispatched command resolve before asserting.
      await new Promise((resolve) => setTimeout(resolve, 30));
      expect(invokeMock.mock.calls.some(([cmd]) => cmd === "project_undo")).toBe(false);
    } finally {
      field.remove();
    }
  });

  it("Mod+Z with no focused field still runs project undo (unchanged)", async () => {
    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );
    await screen.findByRole("heading", { level: 1 });

    fireEvent.keyDown(window, { key: "z", ctrlKey: true });
    await waitFor(() => {
      expect(invokeMock.mock.calls.some(([cmd]) => cmd === "project_undo")).toBe(true);
    });
  });
});
