import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import React from "react";
import { describe, expect, it, vi, beforeEach } from "vite-plus/test";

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
  })),
}));

import { invoke } from "@tauri-apps/api/core";
import App from "../../App";
import { I18nProvider } from "../../i18n";

type ProjectStateResponse = any;

function makeState(
  images: { path: string; enabled?: boolean }[] = [],
  dirty = false,
): ProjectStateResponse {
  const projectImages = images.map((img, idx) => ({
    id: idx,
    image: { path: img.path },
    enabled: img.enabled ?? true,
    lens_group_id: null,
    viewpoint_correction: false,
    wb_kelvin_offset: 0,
    wb_tint_offset: 0,
  }));
  return {
    project_path: "/tmp/project.json",
    autosave_path: null,
    recovery_available: false,
    dirty,
    project: {
      version: 1,
      control_point_assistant: {
        exclude_from_mask_red: false,
        mask_red_threshold: 128,
        exclusion_rects: {},
        missing_pairs_cap: 50,
        sensitivity_preset: "default",
      },
      images: projectImages,
      control_points:
        projectImages.filter((image) => image.enabled).length >= 2
          ? {
              version: 1,
              points: [
                { image_i: 0, image_j: 1, point_i: [64, 64], point_j: [96, 64], enabled: true },
              ],
            }
          : null,
      lens_groups: [],
      patches: [],
      photometric: {
        exposure_comp: "on",
        exposure_mode: "scalar",
        seam: "on",
        seam_mode: "simple",
        mask_behavior: "transparent",
        seam_priority_weight: 1,
        seam_smoothness_weight: 1,
        seam_levels: 4,
        blend: "multiband",
        wb_kelvin: 6500,
        wb_tint: 0,
        zero_overlap: false,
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
      editor_ui: {
        overlays: {
          grid_enabled: true,
          grid_density: 3,
          horizon_enabled: true,
          seam_overlay_enabled: false,
          seam_overlay_mode: "off",
          mask_overlay_enabled: false,
        },
        detail_viewer: {
          mode: "zoom",
          zoom: 4,
          source_image_id: 0,
        },
      },
    },
    recent_projects: [],
    preferences: {
      classic_window: true,
      version: 1,
      gpu_default: "if_available",
      gpu_device_id: null,
      cache_dir: null,
      scratch_dir: null,
      cache_max_mb: 1024,
      preview_preset: "balanced",
      thread_count: { mode: "auto" },
      autosave_enabled: true,
      autosave_interval_sec: 30,
      autosave_keep_n: 50,
      project_backup_keep_n: 25,
    },
    undo: { can_undo: true, can_redo: true, undo_len: 1, redo_len: 1 },
  };
}

beforeEach(() => {
  localStorage.clear();
  // These tests are of the panels: the last start had them.
  localStorage.setItem("aurastitch.pictureWindow", "0");
});

describe("command palette + shortcuts", () => {
  it("opens command palette with Ctrl+K and can run a command", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "project_get") return Promise.resolve(makeState([]));
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    expect(await screen.findByRole("navigation", { name: "Panels" })).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    expect(await screen.findByRole("dialog", { name: /command palette/i })).toBeInTheDocument();

    const search = screen.getByLabelText("Command search");
    fireEvent.change(search, { target: { value: "toggle sidebar" } });
    fireEvent.keyDown(screen.getByRole("dialog", { name: /command palette/i }), { key: "Enter" });

    await waitFor(() => {
      expect(screen.queryByRole("navigation", { name: "Panels" })).not.toBeInTheDocument();
    });
  });
});

describe("hotkey guard", () => {
  it("does not run editor hotkeys while typing in an input", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    const previewPng =
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR4nGNgYAAAAAMAASsJTYQAAAAASUVORK5CYII=";
    const baseState = makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }], false);

    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "project_get") return Promise.resolve(baseState);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "editor_render_preview")
        return Promise.resolve({ png_base64: previewPng, width: 1, height: 1 });
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    // The shell has no live bare-key detail bindings (the editor detail
    // api registers with the old editor container only), so bind the bare
    // "]" key to a live command through the persisted keymap — the same
    // path every shortcut uses. Must precede renderApp: the store reads the
    // keymap once at creation.
    localStorage.setItem(
      "aurastitch.keymap",
      JSON.stringify({ version: 1, overrides: { "]": "tools.batch_builder" } }),
    );

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    // The Create panel gives us a real text input on the new shell.
    fireEvent.click(await screen.findByRole("button", { name: "Open Create Panorama panel" }));
    const outputInput = (await screen.findByLabelText("Output file")) as HTMLInputElement;

    // Typing in an input must NOT trigger the bare-key keymap binding.
    outputInput.focus();
    fireEvent.keyDown(window, { key: "]" });
    await new Promise((r) => setTimeout(r, 10));
    expect(screen.queryByRole("heading", { name: "Batch Builder" })).not.toBeInTheDocument();

    // Outside an input the bare key routes through the command system.
    outputInput.blur();
    fireEvent.keyDown(window, { key: "]" });
    expect(await screen.findByRole("heading", { name: "Batch Builder" })).toBeInTheDocument();
  });
});
