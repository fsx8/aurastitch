import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vite-plus/test";
import { invokeMock, makeState, renderApp } from "./test/appTestHarness";

describe("App (managed config + legacy QTVR)", () => {
  it("shows managed defaults diagnostics in preferences", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(makeState([]));
      if (cmd === "app_plan_open_paths")
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_get") {
        const state = makeState([]);
        state.preferences_sources = { cache_max_mb: "managed" };
        state.managed_defaults_path = "/etc/aurastitch/managed_defaults.json";
        state.managed_defaults_warnings = [
          "managed defaults unreadable (/etc/aurastitch/managed_defaults.json): denied",
        ];
        return Promise.resolve(state);
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    fireEvent.click(screen.getByRole("button", { name: "Tools" }));
    fireEvent.click(await screen.findByRole("button", { name: /^Preferences/ }));

    // The managed-config notices live in the Advanced tab now.
    fireEvent.click(await screen.findByTestId("prefs-tab-advanced"));
    expect(
      await screen.findByText("Some preferences are managed by your admin."),
    ).toBeInTheDocument();
    expect(
      screen.getByText(/Managed defaults: \/etc\/aurastitch\/managed_defaults\.json/),
    ).toBeInTheDocument();
    expect(screen.getByText(/managed defaults unreadable/)).toBeInTheDocument();
  });

  it("passes the legacy QTVR toggle to create jobs", async () => {
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session")
        return Promise.resolve(makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]));
      if (cmd === "app_plan_open_paths")
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      if (cmd === "project_get")
        return Promise.resolve(makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]));
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "job_start_create") return Promise.resolve(`job-create-${JSON.stringify(args)}`);
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();

    fireEvent.click(await screen.findByRole("button", { name: /Create Panorama panel/ }));
    // The checkbox became the audited "Legacy QTVR sidecar" format entry.
    fireEvent.change(await screen.findByRole("combobox", { name: "File format:" }), {
      target: { value: "qtvr_legacy" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create Panorama" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("job_start_create", {
        out_path: null,
        qtvr_legacy: true,
        format: "jpeg",
        individual_layers: false,
        format_options: {
          jpeg_quality: 95,
          jpeg_chroma: "444",
          tiff_bit_depth: 8,
          tiff_compression: "zip",
        },
      });
    });
  });
});
