import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { describe, expect, it, vi } from "vite-plus/test";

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

const ONE_BY_ONE_PNG_BASE64 =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO3Z8h8AAAAASUVORK5CYII=";

function makeState(images: { path: string; enabled?: boolean }[] = []): ProjectStateResponse {
  const projectImages = images.map((img, idx) => ({
    id: idx,
    image: { path: img.path },
    enabled: img.enabled ?? true,
    lens_group_id: null,
  }));
  return {
    project_path: null,
    autosave_path: null,
    recovery_available: false,
    dirty: false,
    undo: { can_undo: false, can_redo: false, undo_len: 0, redo_len: 0 },
    project: {
      version: 1,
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
      photometric: { seam: "on", seam_mode: "graphcut" },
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
          mask_overlay_enabled: false,
        },
        detail_viewer: {
          mode: "zoom",
          zoom: 4,
          source_image_id: null,
        },
      },
      control_point_assistant: {
        exclude_from_mask_red: false,
        mask_red_threshold: 128,
        exclusion_rects: {},
        missing_pairs_cap: 50,
        sensitivity_preset: "default",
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
  };
}

describe("smart masks UX", () => {
  it("renders Smart Mask Suggestions in the Panorama Editor window", async () => {
    // This test is of the panels: the last start had them.
    localStorage.setItem("aurastitch.pictureWindow", "0");
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "project_get")
        return Promise.resolve(makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]));
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "mask_suggest_semantic_plugin_ids") return Promise.resolve(["semantic:empty-v1"]);
      if (cmd === "load_image_preview") {
        return Promise.resolve({
          png_base64: ONE_BY_ONE_PNG_BASE64,
          original_width: 1,
          original_height: 1,
          preview_width: 1,
          preview_height: 1,
        });
      }
      if (cmd === "mask_get_overlay") {
        return Promise.resolve({ png_base64: ONE_BY_ONE_PNG_BASE64, width: 1, height: 1 });
      }
      // PE window IPC (compat renderer + extras read).
      if (cmd === "editor_get_render_extras") {
        return Promise.resolve({ gains: null, seam: null });
      }
      if (cmd === "editor_render_preview") {
        return Promise.resolve({
          png_base64: ONE_BY_ONE_PNG_BASE64,
          width: 2048,
          height: 1024,
          warnings: [],
        });
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    // Masking lives in the Panorama Editor window's AuraStitch
    // section (the MaskingTab chrome retired with the refine inspector).
    fireEvent.click(await screen.findByRole("button", { name: "Panorama Editor" }));
    const peWindow = await screen.findByTestId("panorama-editor-window");
    expect(peWindow).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Mask brush" }));

    expect(await screen.findByText("Smart Mask Suggestions")).toBeInTheDocument();
  });
});
