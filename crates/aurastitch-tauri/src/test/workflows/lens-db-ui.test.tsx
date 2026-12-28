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

function makeState(): ProjectStateResponse {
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
          exif: {
            make_name: "Sony",
            model_name: "ILCE-7RM5",
            lens_model: "FE 24-70mm",
            sensor_width_mm: 35.7,
            sensor_height_mm: 23.8,
            focal_length_mm: 24,
            focal_length_35mm: 24,
            orientation: 1,
            capture_time: "2026-03-08T10:11:12Z",
            provenance: {
              make_name: "exif",
              model_name: "exif",
              lens_model: "exif",
              sensor_width_mm: "exif",
              sensor_height_mm: "exif",
              focal_length_mm: "exif",
              capture_time: "exif",
              orientation: "exif",
            },
            matched_camera_sensor_db: null,
            issues: [],
          },
        },
      ],
      lens_groups: [
        {
          id: "lg0",
          kind: "PinholeRadtan",
          params: { fx: 1, fy: 1, cx: 0, cy: 0, k1: 0, k2: 0, k3: 0, p1: 0, p2: 0 },
        },
      ],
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

describe("Lens DB UI", () => {
  it("reviews ambiguous matches and applies selected candidate", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    const state = makeState();
    const candidate = (entry: string, variant: string, score: number) => ({
      entry_stable_id: entry,
      variant_stable_id: variant,
      entry_payload_hash: "eh",
      variant_payload_hash: "vh",
      query: {
        camera_make: "Sony",
        camera_model: "ILCE-7RM5",
        lens_model: "FE 24-70mm",
        focal_length_mm: 24,
        orientation: 1,
        focus_distance_m: null,
      },
      score: {
        total_score: score,
        camera_score: 0.5,
        lens_score: 0.2,
        focal_length_score: 0.1,
        orientation_score: 0.1,
        focus_score: 0.0,
        reasons: ["ok"],
      },
    });
    const c0 = candidate("sony-fe2470", "v1", 0.91);
    const c1 = candidate("sony-fe2470", "v2", 0.88);

    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(state);
      if (cmd === "app_plan_open_paths")
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      if (cmd === "project_get") return Promise.resolve(state);
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "image_dimensions") return Promise.resolve({ width: 10, height: 10 });
      if (cmd === "project_lens_db_auto_match") {
        expect(args?.lens_group_id).toBe("lg0");
        return Promise.resolve({
          global_db_path: "/tmp/lens_db.json",
          query_count: 1,
          mixed_queries: false,
          outcome: {
            status: "ambiguous",
            query: c0.query,
            candidates: [c0, c1],
            guidance: ["pick one"],
          },
        });
      }
      if (cmd === "project_lens_db_apply_resolved_match") {
        expect(args?.lens_group_id).toBe("lg0");
        expect(args?.resolved?.candidate?.variant_stable_id).toBe("v2");
        return Promise.resolve(state);
      }
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    fireEvent.click(await screen.findByRole("button", { name: "Open Source Images panel" }));
    fireEvent.click(await screen.findByTestId("source-images-panel"));
    fireEvent.click(document.querySelector('tr[data-image-id="0"]')!);
    fireEvent.click((await screen.findByText("AuraStitch extras")).closest("button")!);
    fireEvent.click(screen.getByRole("button", { name: "Lens & metadata" }));
    fireEvent.click(screen.getByRole("button", { name: /Lens DB auto-match/ }));

    const reviewDialog = await screen.findByRole("dialog", { name: /Lens DB match review/ });

    // Scope to the review dialog: the shell's Simple/Advanced radio is a
    // radiogroup outside it.
    const radios = within(reviewDialog).getAllByRole("radio");
    expect(radios.length).toBe(2);
    fireEvent.click(radios[1]);
    fireEvent.click(screen.getByRole("button", { name: "Apply match" }));
    // Confirm dialog
    const confirm = await screen.findByRole("dialog", { name: /Apply lens DB match/ });
    fireEvent.click(within(confirm).getByRole("button", { name: "Apply" }));

    await waitFor(() => {
      expect(
        invokeMock.mock.calls.some((c) => c[0] === "project_lens_db_apply_resolved_match"),
      ).toBe(true);
    });
  });

  it("persists a no-match decision for no_match outcomes", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    const state = makeState();
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(state);
      if (cmd === "app_plan_open_paths")
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      if (cmd === "project_get") return Promise.resolve(state);
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "image_dimensions") return Promise.resolve({ width: 10, height: 10 });
      if (cmd === "project_lens_db_auto_match") {
        return Promise.resolve({
          global_db_path: "/tmp/lens_db.json",
          query_count: 1,
          mixed_queries: false,
          outcome: {
            status: "no_match",
            query: { camera_make: "Sony" },
            reason: "no match",
            guidance: ["import a profile"],
          },
        });
      }
      if (cmd === "project_lens_db_record_outcome") {
        expect(args?.lens_group_id).toBe("lg0");
        expect(args?.outcome?.status).toBe("no_match");
        return Promise.resolve(state);
      }
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Open Source Images panel" }));
    fireEvent.click(await screen.findByTestId("source-images-panel"));
    fireEvent.click(document.querySelector('tr[data-image-id="0"]')!);
    fireEvent.click((await screen.findByText("AuraStitch extras")).closest("button")!);
    fireEvent.click(screen.getByRole("button", { name: "Lens & metadata" }));
    fireEvent.click(screen.getByRole("button", { name: /Lens DB auto-match/ }));
    expect(await screen.findByRole("dialog", { name: /Lens DB match review/ })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Persist no match" }));
    const confirm = await screen.findByRole("dialog", { name: /Persist decision/ });
    fireEvent.click(within(confirm).getByRole("button", { name: "Persist" }));
    await waitFor(() => {
      expect(invokeMock.mock.calls.some((c) => c[0] === "project_lens_db_record_outcome")).toBe(
        true,
      );
    });
  });

  it("previews and commits lens DB save with structured diff", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    const state = makeState();
    const preview = {
      target: {
        mode: "create_entry",
        entry_stable_id: "lg0",
        display_name: "x",
        camera_make: "Sony",
        camera_model: "ILCE",
        lens_model: "FE",
        lens_aliases: [],
        variant_stable_id: "default",
      },
      diffs: [{ field_path: "params.fx", before: 1, after: 2 }],
      compatibility: {
        matching_project_ids: [],
        matching_lens_group_ids: ["lg0"],
        matching_image_ids: [0],
      },
      will_create_backup: true,
      backup_id: "b0",
    };
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(state);
      if (cmd === "app_plan_open_paths")
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      if (cmd === "project_get") return Promise.resolve(state);
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "image_dimensions") return Promise.resolve({ width: 10, height: 10 });
      if (cmd === "project_lens_db_prepare_save") {
        expect(args?.lens_group_id).toBe("lg0");
        return Promise.resolve({ global_db_path: "/tmp/lens_db.json", preview });
      }
      if (cmd === "project_lens_db_commit_save") {
        expect(args?.preview?.diffs?.length).toBe(1);
        return Promise.resolve({ global_db_path: "/tmp/lens_db.json", backups: 1 });
      }
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Open Source Images panel" }));
    fireEvent.click(await screen.findByTestId("source-images-panel"));
    fireEvent.click(document.querySelector('tr[data-image-id="0"]')!);
    fireEvent.click((await screen.findByText("AuraStitch extras")).closest("button")!);
    fireEvent.click(screen.getByRole("button", { name: "Lens & metadata" }));
    fireEvent.click(screen.getByRole("button", { name: /Save lens DB entry/ }));

    expect(
      await screen.findByRole("dialog", { name: /Save lens group to lens DB/ }),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Preview changes" }));
    expect(await screen.findByText(/Structured diff/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Commit" }));
    const confirm = await screen.findByRole("dialog", { name: /Commit lens DB save/ });
    fireEvent.click(within(confirm).getByRole("button", { name: "Commit" }));
    await waitFor(() => {
      expect(invokeMock.mock.calls.some((c) => c[0] === "project_lens_db_commit_save")).toBe(true);
    });
  });

  it("previews create-variant saves when the entry already exists", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    const state = makeState();
    state.project.lens_db_decisions = {
      lg0: {
        status: "matched",
        candidate: {
          entry_stable_id: "sony-fe2470",
          variant_stable_id: "v1",
          entry_payload_hash: "eh",
          variant_payload_hash: "vh",
          query: {
            camera_make: "Sony",
            camera_model: "ILCE-7RM5",
            lens_model: "FE 24-70mm",
            focal_length_mm: 24,
            orientation: 1,
            focus_distance_m: null,
          },
          score: {
            total_score: 0.9,
            camera_score: 0.5,
            lens_score: 0.2,
            focal_length_score: 0.1,
            orientation_score: 0.1,
            focus_score: 0,
            reasons: [],
          },
        },
        alternatives: [],
      },
    };
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(state);
      if (cmd === "app_plan_open_paths")
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      if (cmd === "project_get") return Promise.resolve(state);
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "image_dimensions") return Promise.resolve({ width: 10, height: 10 });
      if (cmd === "project_lens_db_prepare_save") {
        expect(args?.target?.mode).toBe("create_variant");
        expect(args?.target?.entry_stable_id).toBe("sony-fe2470");
        expect(args?.target?.variant_stable_id).toBe("v2");
        return Promise.resolve({
          global_db_path: "/tmp/lens_db.json",
          preview: {
            target: args?.target,
            diffs: [],
            compatibility: {
              matching_project_ids: [],
              matching_lens_group_ids: ["lg0"],
              matching_image_ids: [0],
            },
            will_create_backup: false,
            backup_id: null,
          },
        });
      }
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Open Source Images panel" }));
    fireEvent.click(await screen.findByTestId("source-images-panel"));
    fireEvent.click(document.querySelector('tr[data-image-id="0"]')!);
    fireEvent.click((await screen.findByText("AuraStitch extras")).closest("button")!);
    fireEvent.click(screen.getByRole("button", { name: "Lens & metadata" }));
    fireEvent.click(screen.getByRole("button", { name: /Save lens DB entry/ }));
    fireEvent.change(await screen.findByLabelText("Variant id"), { target: { value: "v2" } });
    fireEvent.click(screen.getByRole("button", { name: "Preview changes" }));
    await waitFor(() => {
      expect(invokeMock.mock.calls.some((c) => c[0] === "project_lens_db_prepare_save")).toBe(true);
    });
  });

  it("shows persisted lens DB decisions on reopen", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    const state = makeState();
    state.project.lens_db_decisions = {
      lg0: {
        status: "no_match",
        query: { camera_make: "Sony" },
        reason: "no compatible entries",
        guidance: ["import a profile"],
      },
    };
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(state);
      if (cmd === "app_plan_open_paths")
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      if (cmd === "project_get") return Promise.resolve(state);
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "image_dimensions") return Promise.resolve({ width: 10, height: 10 });
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Open Source Images panel" }));
    fireEvent.click(await screen.findByTestId("source-images-panel"));
    fireEvent.click(document.querySelector('tr[data-image-id="0"]')!);
    fireEvent.click((await screen.findByText("AuraStitch extras")).closest("button")!);
    expect(await screen.findByText(/Lens DB decision `lg0`: no match/)).toBeInTheDocument();
  });
});
