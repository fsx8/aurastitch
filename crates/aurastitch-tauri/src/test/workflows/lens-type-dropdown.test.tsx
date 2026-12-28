import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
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
    close: vi.fn(),
  })),
}));

import { invoke } from "@tauri-apps/api/core";
import App from "../../App";
import { I18nProvider } from "../../i18n";

type ProjectStateResponse = any;

beforeEach(() => {
  const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
  invokeMock.mockReset();
});

function makeState(lensGroup: Record<string, unknown>): ProjectStateResponse {
  return {
    project_path: null,
    autosave_path: null,
    recovery_available: false,
    dirty: false,
    undo: { can_undo: false, can_redo: false, undo_len: 0, redo_len: 0 },
    project: {
      version: 1,
      images: [
        {
          id: 0,
          image: { path: "/abs/a.png" },
          enabled: true,
          viewpoint_correction: false,
          lens_group_id: "lg0",
          wb_kelvin_offset: 0,
          wb_tint_offset: 0,
          exposure_group_id: null,
          wb_group_id: null,
          camera_metadata_override: null,
          exif: null,
        },
      ],
      lens_groups: [lensGroup],
      lens_db_decisions: {},
      lens_group_camera_overrides: {},
      metadata_placement: {
        enabled: true,
        already_positioned_mode: "auto",
        detected_already_positioned: false,
        detection_reason: null,
        images: {},
      },
      rig: null,
      stereo: null,
      editor: {
        global_yaw_deg: 0,
        global_pitch_deg: 0,
        global_roll_deg: 0,
        projection: "spherical",
        projection_settings: {},
        crop_rect: null,
        output_width: 2048,
        output_height: 1024,
        rectilinear_hfov_deg: 90,
      },
      editor_ui: {
        overlays: { grid_enabled: true, grid_density: 3, horizon_enabled: true },
        detail_viewer: { mode: "zoom", zoom: 4, source_image_id: null },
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
      language: "en",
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
      monitor_color_preview: { mode: "off", manual_profile: null, per_monitor_profiles: {} },
    },
  };
}

const PINHOLE_GROUP = {
  id: "lg0",
  kind: "PinholeRadtan",
  params: { fx: 1400, fy: 1400, cx: 959.5, cy: 639.5, k1: 0, k2: 0, k3: 0, p1: 0, p2: 0 },
};

describe("Lens Settings: input lens-model (Type) dropdown", () => {
  it("offers the three lens types and switches the group to the fisheye model", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    const fisheyeGroup = {
      id: "lg0",
      kind: "FisheyeEquidistant",
      params: {
        fx: 800.0 / Math.PI,
        fy: 800.0 / Math.PI,
        cx: 959.5,
        cy: 639.5,
        k1: 0,
        k2: 0,
        k3: 0,
        p1: 0,
        p2: 0,
        fisheye: { format: "Circular", fov_deg: 180.0 },
      },
    };
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session")
        return Promise.resolve(makeState(PINHOLE_GROUP));
      if (cmd === "app_plan_open_paths")
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      if (cmd === "project_get") return Promise.resolve(makeState(PINHOLE_GROUP));
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "image_dimensions") return Promise.resolve({ width: 1920, height: 1280 });
      if (cmd === "lens_profiles_get_status")
        return Promise.resolve({ lens_groups: [], profiles: [] });
      if (cmd === "project_lens_group_set_model") {
        expect(args?.lens_group_id).toBe("lg0");
        expect(args?.model).toBe("fisheye-equidistant");
        expect(args?.circle_format).toBe("circular");
        expect(args?.fov_deg).toBe(180.0);
        return Promise.resolve(makeState(fisheyeGroup));
      }
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    fireEvent.click(await screen.findByRole("button", { name: "Open Lens Settings panel" }));
    const panel = await screen.findByTestId("lens-settings-panel");

    const typeSelect = within(panel).getByRole("combobox", {
      name: "Lens type",
    }) as HTMLSelectElement;
    const options = Array.from(typeSelect.options).map((o) => o.value);
    expect(options).toEqual(["rectilinear", "circular-fisheye", "fullframe-fisheye"]);
    expect(typeSelect.value).toBe("rectilinear");

    fireEvent.change(typeSelect, { target: { value: "circular-fisheye" } });

    await waitFor(() => {
      expect(invokeMock.mock.calls.some((c) => c[0] === "project_lens_group_set_model")).toBe(true);
    });
    // The returned project state carries the fisheye kind; the dropdown
    // reflects it (factory-recognized default seeding works the same way).
    await waitFor(() => {
      const select = screen.getByRole("combobox", { name: "Lens type" }) as HTMLSelectElement;
      expect(select.value).toBe("circular-fisheye");
    });
  });
});
