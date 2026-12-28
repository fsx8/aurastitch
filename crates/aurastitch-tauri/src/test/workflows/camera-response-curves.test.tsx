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
    onCloseRequested: vi.fn().mockResolvedValue(() => {}),
  })),
}));

import { invoke } from "@tauri-apps/api/core";
import App from "../../App";
import { I18nProvider } from "../../i18n";

const ONE_BY_ONE_PNG_BASE64 =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO3Z8h8AAAAASUVORK5CYII=";

function makeState() {
  return {
    project_path: null,
    autosave_path: null,
    recovery_available: false,
    dirty: false,
    undo: { can_undo: false, can_redo: false, undo_len: 0, redo_len: 0 },
    editor_preview_mode: "display_referred",
    project: {
      version: 1,
      stitch_mode: "panorama",
      planar: { transform_model: "homography", reference_image_id: null },
      images: [
        {
          id: 0,
          image: { path: "/abs/a.png" },
          enabled: true,
          lens_group_id: "lg-a",
          bracket_id: "bracket-a",
          exposure_value: 1,
          exif: { make_name: "Canon", model_name: "R5" },
        },
        {
          id: 1,
          image: { path: "/abs/b.png" },
          enabled: true,
          lens_group_id: "lg-a",
          bracket_id: "bracket-a",
          exposure_value: 2,
          exif: { make_name: "Canon", model_name: "R5" },
        },
      ],
      control_points: {
        version: 1,
        points: [{ image_i: 0, image_j: 1, point_i: [64, 64], point_j: [96, 64], enabled: true }],
      },
      lens_groups: [{ id: "lg-a", label: "Lens A" }],
      response_curves: [],
      lens_group_response_curves: {},
      image_response_curves: {},
      photometric: {
        exposure_comp: "off",
        exposure_mode: "scalar",
        seam: "off",
        seam_mode: "simple",
        mask_behavior: "transparent",
        seam_priority_weight: 1,
        seam_smoothness_weight: 0.1,
        seam_levels: 1,
        blend: "feather",
        wb_kelvin: 5500,
        wb_tint: 0,
        zero_overlap: false,
        hdr_workflow: "merge_to_hdr",
        tonemap: { exposure: 0, contrast: 1, saturation: 1, gamma: 2.2 },
      },
      editor: {
        global_yaw_deg: 0,
        global_pitch_deg: 0,
        global_roll_deg: 0,
        view_offset_u: 0,
        view_offset_v: 0,
        projection: "spherical",
        output_width: 512,
        output_height: 256,
      },
      parallax: { mode: "off", planes: [], depth_hints: { enabled: false }, seam: {} },
      editor_ui: {
        overlays: {
          grid_enabled: false,
          grid_density: 3,
          horizon_enabled: false,
          seam_overlay_enabled: false,
          seam_overlay_mode: "lines",
          mask_overlay_enabled: false,
          exposure_overlay_enabled: false,
          exposure_overlay_mode: "ev",
          ghost_overlay_enabled: false,
          cost_overlay_enabled: false,
        },
        detail_viewer: { mode: "zoom", zoom: 4, source_image_id: null },
        post_process: { preview_mode: "display_referred" },
      },
      patches: [],
      control_point_assistant: {
        exclude_from_mask_red: false,
        mask_red_threshold: 128,
        exclusion_rects: {},
        missing_pairs_cap: 50,
        sensitivity_preset: "default",
      },
    },
    recent_projects: [],
    recent_files: [],
    session_restore_enabled: true,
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
      autosave_enabled: false,
      autosave_interval_sec: 30,
      autosave_keep_n: 50,
      project_backup_keep_n: 25,
      monitor_color_preview: { mode: "off", manual_profile: null, per_monitor_profiles: {} },
    },
  };
}

describe("response curve workflow", () => {
  it("estimates, stores, and assigns a response curve", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    let curState: any = makeState();
    const estimatedAsset = {
      version: 1,
      id: "response-curve::canon::r5::abc123",
      name: "canon::r5 response curve",
      camera_model_key: "canon::r5",
      channels: { channels: "mono", samples: Array.from({ length: 256 }, (_, i) => i / 255) },
      provenance: {
        source_kind: "estimated_bracket_set",
        source_label: "bracket://bracket-a",
        tool_version: "0.1.0",
        content_hash: "abc123",
      },
    };

    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "project_get") return Promise.resolve(curState);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "editor_render_preview")
        return Promise.resolve({
          png_base64: ONE_BY_ONE_PNG_BASE64,
          width: 100,
          height: 50,
          warnings: [],
        });
      if (cmd === "vignetting_get_preview")
        return Promise.resolve({ png_base64: ONE_BY_ONE_PNG_BASE64 });
      if (cmd === "project_set_lens_group_response_curve") {
        curState = {
          ...curState,
          dirty: true,
          project: {
            ...curState.project,
            lens_group_response_curves: {
              ...curState.project.lens_group_response_curves,
              [String(args.lens_group_id)]: { explicit: { asset_id: args.asset_id } },
            },
          },
        };
        return Promise.resolve(curState);
      }
      if (cmd === "project_estimate_response_curve") {
        return Promise.resolve({
          bracket_id: args.bracket_id,
          image_ids: [0, 1],
          estimate: {
            asset: estimatedAsset,
            metrics: {
              coverage: 0.82,
              residual_mean: 0.03,
              residual_p95: 0.05,
              sample_count: 128,
              warnings: [],
            },
          },
        });
      }
      if (cmd === "project_store_response_curve_asset") {
        curState = {
          ...curState,
          dirty: true,
          project: {
            ...curState.project,
            response_curves: [args.asset],
          },
        };
        return Promise.resolve(curState);
      }
      if (cmd === "project_set_image_response_curve") {
        curState = {
          ...curState,
          dirty: true,
          project: {
            ...curState.project,
            image_response_curves: {
              ...curState.project.image_response_curves,
              [String(args.image_id)]: { explicit: { asset_id: args.asset_id } },
            },
          },
        };
        return Promise.resolve(curState);
      }
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );
    // The Exposure panel hosts the response-curve flow — the
    // "+" tool estimates from the bracket set, stores the asset, and assigns
    // it to the project's first lens group in one step.
    fireEvent.click(await screen.findByRole("button", { name: "Open Exposure panel" }));

    const estimateButton = await screen.findByRole("button", {
      name: "Estimate response curve",
    });
    await waitFor(() => expect(estimateButton).not.toBeDisabled());
    fireEvent.click(estimateButton);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("project_estimate_response_curve", {
        bracket_id: "bracket-a",
      });
    });
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("project_store_response_curve_asset", {
        asset: estimatedAsset,
      });
    });
    // Exact-pinned to the backend contract (snake_case params of
    // `project_set_lens_group_response_curve` — a wrong key would be rejected
    // by Tauri on the desktop runtime, so this cannot regress silently).
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("project_set_lens_group_response_curve", {
        lens_group_id: "lg-a",
        selection_mode: "explicit",
        asset_id: "response-curve::canon::r5::abc123",
      });
    });
  });
});
