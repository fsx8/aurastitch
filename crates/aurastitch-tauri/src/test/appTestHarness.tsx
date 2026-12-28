import { render } from "@testing-library/react";
import React from "react";
import { beforeEach, vi, type Mock } from "vite-plus/test";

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
    close: vi.fn(),
  })),
}));

import { invoke } from "@tauri-apps/api/core";
import App from "../App";
import { I18nProvider } from "../i18n";

export type ProjectStateResponse = any;
export const invokeMock = invoke as unknown as Mock<(...args: any[]) => any>;

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  // These tests are of the panels: the last start had them.
  localStorage.setItem("aurastitch.pictureWindow", "0");
});

export function renderApp() {
  return render(
    <I18nProvider>
      <App />
    </I18nProvider>,
  );
}

export function makeState(
  images: { path: string; enabled?: boolean }[] = [],
  dirty = false,
): ProjectStateResponse {
  const projectImages = images.map((img, idx) => ({
    id: idx,
    image: { path: img.path },
    enabled: img.enabled ?? true,
    lens_group_id: null,
  }));
  const enabledImages = projectImages.filter((image) => image.enabled).length;

  return {
    project_path: null,
    autosave_path: null,
    recovery_available: false,
    dirty,
    undo: { can_undo: false, can_redo: false, undo_len: 0, redo_len: 0 },
    project: {
      version: 1,
      images: projectImages,
      control_points:
        enabledImages >= 2
          ? {
              version: 1,
              points: [
                {
                  image_i: 0,
                  image_j: 1,
                  point_i: [64, 64],
                  point_j: [96, 64],
                  enabled: true,
                },
              ],
            }
          : null,
      control_point_assistant: {
        exclude_from_mask_red: false,
        mask_red_threshold: 128,
        exclusion_rects: {},
        missing_pairs_cap: 50,
        sensitivity_preset: "default",
      },
      rig: {
        version: 1,
        name: "stereo",
        slots: [
          {
            id: "left",
            label: "Left",
            rotation_rig_from_cam: [
              [1, 0, 0],
              [0, 1, 0],
              [0, 0, 1],
            ],
            translation_rig: null,
            lock_rotation: true,
            lock_translation: true,
          },
          {
            id: "right",
            label: "Right",
            rotation_rig_from_cam: [
              [1, 0, 0],
              [0, 1, 0],
              [0, 0, 1],
            ],
            translation_rig: null,
            lock_rotation: true,
            lock_translation: true,
          },
        ],
        instances: [{ id: "capture0", slots: { left: 0, right: 1 } }],
      },
      stereo: null,
      photometric: {
        // The shipped default is seam "off"; the harness uses "on" + the
        // optimum mode so the PE window renders the seam tool enabled (tests
        // that exercise the seam-off guard override this explicitly).
        seam: "on",
        seam_mode: "graphcut",
        blend: "feather",
        exposure_mode: "off",
      } as ProjectStateResponse["project"]["photometric"],
      metadata: {
        gps: { lat_deg: 37.25, lon_deg: -122.5, alt_m: 5 },
        heading_deg: 90,
        pitch_deg: 1.5,
        roll_deg: -2,
      },
      metadata_placement: {
        enabled: true,
        already_positioned_mode: "auto",
        detected_already_positioned: false,
        detection_reason: null,
        images: {},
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
          mask_overlay_enabled: false,
        },
        detail_viewer: {
          mode: "zoom",
          zoom: 4,
          source_image_id: null,
        },
      },
    },
    recent_projects: [],
    recent_files: [],
    session_restore_enabled: true,
    preferences_sources: {},
    managed_defaults_path: null,
    managed_defaults_warnings: [],
    preferences: {
      version: 1,
      classic_window: true,
      ui_mode: "advanced",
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

export function fileWithPath(name: string, path: string): File {
  const file = new File(["x"], name, { type: "image/png" });
  Object.defineProperty(file, "path", { value: path, writable: false });
  return file;
}
