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
import { openAuraStitchExtras } from "./openAuraStitchExtras";

function makeState(): any {
  return {
    project_path: "/abs/project.json",
    autosave_path: null,
    recovery_available: false,
    dirty: false,
    undo: { can_undo: false, can_redo: false, undo_len: 0, redo_len: 0 },
    project: {
      version: 1,
      images: [
        { id: 0, image: { path: "/abs/a.png" }, enabled: true, lens_group_id: "g1" },
        { id: 1, image: { path: "/abs/b.png" }, enabled: true, lens_group_id: "g1" },
      ],
      lens_groups: [
        {
          id: "g1",
          kind: "PinholeRadtan",
          params: { fx: 10, fy: 11, cx: 0, cy: 0, k1: 0, k2: 0, k3: 0, p1: 0, p2: 0 },
        },
      ],
      lens_profiles: [],
      lens_profile_bindings: {},
      photometric: {
        exposure_comp: "off",
        exposure_mode: "scalar",
        seam: "off",
        seam_mode: "simple",
        mask_behavior: "transparent",
        seam_priority_weight: 1,
        seam_smoothness_weight: 0.25,
        seam_levels: 1,
        blend: "feather",
        wb_kelvin: 6500,
        wb_tint: 0,
        zero_overlap: false,
        vignetting_strength: 1,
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
          seam_overlay_mode: "lines",
          mask_overlay_enabled: false,
          exposure_overlay_enabled: false,
          exposure_overlay_mode: "ev",
          ghost_overlay_enabled: false,
          cost_overlay_enabled: false,
        },
        detail_viewer: { mode: "zoom", zoom: 4, source_image_id: null },
      },
      control_point_assistant: {
        exclude_from_mask_red: false,
        mask_red_threshold: 128,
        exclusion_rects: {},
        missing_pairs_cap: 50,
        sensitivity_preset: "default",
      },
      patches: [],
    },
    recent_projects: [],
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

describe("App (calibration assistant)", () => {
  it("invokes calibration solve without mutating project", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "project_get") return Promise.resolve(makeState());
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "lens_profiles_get_status")
        return Promise.resolve({ profiles: [], lens_groups: [] });
      if (cmd === "calibration_solve_lens_group") {
        return Promise.resolve({
          lens_group_id: "g1",
          before_params: { fx: 10, fy: 11, cx: 0, cy: 0, k1: 0, k2: 0, k3: 0, p1: 0, p2: 0 },
          profile_preview: {
            version: 1,
            id: "preview",
            name: "Calibration Preview",
            kind: "PinholeRadtan",
            params: { fx: 20, fy: 20, cx: 0, cy: 0, k1: -0.1, k2: 0.02, k3: 0, p1: 0, p2: 0 },
          },
          analysis: {
            metrics: {
              mean_reprojection_error_px: 0.5,
              rms_reprojection_error_px: 0.8,
              observations: 100,
              tracks: 50,
              residual_histogram: [],
              worst_tracks: [],
              coverage: { bins_x: 8, bins_y: 6, by_image: [0.3], min: 0.3, mean: 0.3 },
            },
            recommendation: { status: "pass", message: "ok" },
          },
        });
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Open Lens Settings panel" }));
    await openAuraStitchExtras();
    expect(await screen.findByRole("button", { name: /Reapply out-of-sync/i })).toBeInTheDocument();
    expect(await screen.findByText(/Calibration Assistant/i)).toBeInTheDocument();

    fireEvent.click(await screen.findByRole("button", { name: /Solve Calibration/i }));

    await waitFor(() => {
      expect(invokeMock.mock.calls.some((c) => c[0] === "calibration_solve_lens_group")).toBe(true);
    });
    // Solve step is preview-only; saving would invoke project_lens_profile_add.
    expect(invokeMock.mock.calls.some((c) => c[0] === "project_lens_profile_add")).toBe(false);
  });

  it("saves calibration profile via single undoable command", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "project_get") return Promise.resolve(makeState());
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "lens_profiles_get_status")
        return Promise.resolve({ profiles: [], lens_groups: [] });
      if (cmd === "calibration_solve_lens_group") {
        return Promise.resolve({
          lens_group_id: "g1",
          before_params: { fx: 10, fy: 11, cx: 0, cy: 0, k1: 0, k2: 0, k3: 0, p1: 0, p2: 0 },
          profile_preview: {
            version: 1,
            id: "preview",
            name: "Calibration Preview",
            kind: "PinholeRadtan",
            params: { fx: 20, fy: 20, cx: 0, cy: 0, k1: -0.1, k2: 0.02, k3: 0, p1: 0, p2: 0 },
          },
          analysis: {
            metrics: {
              mean_reprojection_error_px: 0.5,
              rms_reprojection_error_px: 0.8,
              observations: 100,
              tracks: 50,
              residual_histogram: [],
              worst_tracks: [],
              coverage: { bins_x: 8, bins_y: 6, by_image: [0.3], min: 0.3, mean: 0.3 },
            },
            recommendation: { status: "pass", message: "ok" },
          },
        });
      }
      if (cmd === "calibration_save_profile") {
        // Minimal plausible state update.
        const s = makeState();
        s.project.lens_profiles = [
          {
            version: 1,
            id: "p_saved",
            name: args?.name ?? "Saved",
            kind: "PinholeRadtan",
            params: { fx: 20, fy: 20, cx: 0, cy: 0, k1: -0.1, k2: 0.02, k3: 0, p1: 0, p2: 0 },
          },
        ];
        return Promise.resolve({ profile_id: "p_saved", state: s });
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Open Lens Settings panel" }));
    await openAuraStitchExtras();
    fireEvent.click(await screen.findByRole("button", { name: /Solve Calibration/i }));

    await waitFor(() => {
      expect(invokeMock.mock.calls.some((c) => c[0] === "calibration_solve_lens_group")).toBe(true);
    });

    fireEvent.click(await screen.findByRole("button", { name: /Save Profile/i }));

    await waitFor(() => {
      expect(invokeMock.mock.calls.some((c) => c[0] === "calibration_save_profile")).toBe(true);
    });
    expect(invokeMock.mock.calls.some((c) => c[0] === "project_lens_profile_add")).toBe(false);
    expect(
      invokeMock.mock.calls.some((c) => c[0] === "project_lens_profile_apply_to_lens_group"),
    ).toBe(false);
  });
});
