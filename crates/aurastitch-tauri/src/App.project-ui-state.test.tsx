import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vite-plus/test";
import { projectUiStateStorageKey } from "./app/projectUiState";
import { invokeMock, makeState, renderApp } from "./test/appTestHarness";

function makeProjectState() {
  const state = makeState([
    { path: "/abs/a.png", enabled: true },
    { path: "/abs/b.png", enabled: true },
  ]);
  state.project_path = "/tmp/demo.aurastitch.json";
  return state;
}

describe("App project UI state", () => {
  it("restores the persisted legacy-QTVR preference and ignores retired tray keys", async () => {
    const state = makeProjectState();
    localStorage.setItem(
      projectUiStateStorageKey(state.project_path),
      JSON.stringify({
        active_refine_tool: "masking",
        export: { legacy_qtvr: true },
        operations_open: true,
      }),
    );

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
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();

    // The operations tray is retired (progress lives in the modal
    // dialog + the Job History dialog); the persisted tray key is ignored.
    expect(
      await screen.findByRole("button", { name: "Open Source Images panel" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Hide operations" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Open Create Panorama panel" }));
    // The persisted legacy-QTVR preference selects the audited
    // "Legacy QTVR sidecar" format entry in the Create panel.
    expect(await screen.findByRole("combobox", { name: "File format:" })).toHaveValue(
      "qtvr_legacy",
    );
  });

  it("persists export state per project without the retired tray/refine keys", async () => {
    const state = makeProjectState();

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
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "editor_get_render_extras") return Promise.resolve({ gains: null, seam: null });
      if (cmd === "editor_render_preview")
        return Promise.resolve({ png_base64: "", width: 1, height: 1, warnings: [] });
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    localStorage.setItem(
      projectUiStateStorageKey(state.project_path),
      JSON.stringify({
        active_refine_tool: "preview",
        compare_mode: "none",
        expanded_inspector_sections: { retouch: true },
        operations_open: true,
      }),
    );

    renderApp();

    // retired the refine-inspector keys, the tray key — the
    // per-project persistence carries export state only (a persisted copy of
    // the retired keys is rewritten without them).
    await waitFor(() => {
      const saved = JSON.parse(
        localStorage.getItem(projectUiStateStorageKey(state.project_path)) ?? "{}",
      );
      expect(saved).not.toHaveProperty("operations_open");
      expect(saved).not.toHaveProperty("active_refine_tool");
      expect(saved).not.toHaveProperty("compare_mode");
      expect(saved).not.toHaveProperty("expanded_inspector_sections");
      expect(saved.export).toEqual({ legacy_qtvr: false, latest_output_path: null });
    });
  });
});
