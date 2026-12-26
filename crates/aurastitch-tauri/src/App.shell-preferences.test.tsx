import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vite-plus/test";
import { fileWithPath, invokeMock, makeState, renderApp } from "./test/appTestHarness";

async function openSettings() {
  fireEvent.click(screen.getByRole("button", { name: "Tools" }));
  fireEvent.click(await screen.findByRole("button", { name: /^Preferences/ }));
  // The GPU/monitor/cache controls live in the Advanced tab.
  fireEvent.click(await screen.findByTestId("prefs-tab-advanced"));
}

async function okPreferences() {
  fireEvent.click(screen.getByRole("button", { name: "OK" }));
}

describe("App (shell / preferences + batch)", () => {
  it("saves manual monitor ICC preview preferences", async () => {
    invokeMock.mockImplementation((cmd: string, args?: any) => {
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
      if (cmd === "project_get") return Promise.resolve(makeState([]));
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "settings_get_monitor_preview_status") {
        return Promise.resolve({
          current_monitor: {
            key: "Studio Display|5120x2880|0,0|2.000",
            name: "Studio Display",
            position: [0, 0],
            size: [5120, 2880],
            scale_factor: 2,
          },
          available_monitors: [],
          mode: "automatic",
          resolved_source: "automatic_fallback",
          resolved_profile_path: null,
          resolved_profile_description: null,
          applied: false,
          warnings: [],
        });
      }
      if (cmd === "settings_set_preferences")
        return Promise.resolve({ version: 1, preferences: args?.preferences });
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    await openSettings();

    const mode = (await screen.findByLabelText("Monitor ICC preview")) as HTMLSelectElement;
    fireEvent.change(mode, { target: { value: "manual" } });
    fireEvent.change(await screen.findByLabelText("manual-monitor-icc-path"), {
      target: { value: "/profiles/reference.icc" },
    });
    await okPreferences();

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("settings_set_preferences", {
        preferences: expect.objectContaining({
          monitor_color_preview: {
            mode: "manual",
            manual_profile: "/profiles/reference.icc",
            per_monitor_profiles: {},
          },
        }),
      });
    });
  });

  it("saves specific gpu and scratch preferences", async () => {
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices")
        return Promise.resolve([
          {
            id: "vulkan:10de:1b80:RTX 1080",
            name: "RTX 1080",
            backend: "Vulkan",
            device_type: "DiscreteGpu",
            vendor: 4318,
            device: 7040,
          },
        ]);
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
      if (cmd === "project_get") return Promise.resolve(makeState([]));
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "settings_set_preferences")
        return Promise.resolve({ version: 1, preferences: args?.preferences });
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    await openSettings();

    const gpuDefault = (await screen.findByLabelText("GPU acceleration")) as HTMLSelectElement;
    fireEvent.change(gpuDefault, { target: { value: "specific" } });
    fireEvent.change(await screen.findByLabelText("GPU device"), {
      target: { value: "vulkan:10de:1b80:RTX 1080" },
    });
    // The scratch slot lives on Folders & Files (7-tab layout).
    fireEvent.click(screen.getByTestId("prefs-tab-folders_files"));
    fireEvent.change(await screen.findByPlaceholderText("(default app scratch dir)"), {
      target: { value: "/tmp/aurastitch-scratch" },
    });
    await okPreferences();

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("settings_set_preferences", {
        preferences: expect.objectContaining({
          gpu_default: "specific",
          gpu_device_id: "vulkan:10de:1b80:RTX 1080",
          scratch_dir: "/tmp/aurastitch-scratch",
        }),
      });
    });
  });

  it("persists language preference", async () => {
    invokeMock.mockImplementation((cmd: string, args?: any) => {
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
      if (cmd === "project_get") return Promise.resolve(makeState([]));
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "settings_set_preferences")
        return Promise.resolve({ version: 1, preferences: args?.preferences });
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    fireEvent.click(screen.getByRole("button", { name: "Tools" }));
    fireEvent.click(await screen.findByRole("button", { name: /^Preferences/ }));

    const language = (await screen.findByLabelText("Language")) as HTMLSelectElement;
    fireEvent.change(language, { target: { value: "es" } });
    await okPreferences();

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("settings_set_preferences", {
        preferences: expect.objectContaining({ language: "es" }),
      });
    });
  });

  it("shows adapter switch confirmation before changing blend adapters", async () => {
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
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "plugins_inventory") {
        return Promise.resolve({
          items: [
            {
              kind: "blend",
              id: "blend:external",
              available: true,
              status: "warning",
              message: "requires pinned toolchain",
              deterministic_ready: false,
              selected_by_project: false,
              capabilities: [],
              tool_ids: [],
              tool_statuses: [],
            },
          ],
        });
      }
      if (cmd === "adapters_status") {
        return Promise.resolve({
          user_config_path: "/tmp/adapters.user.json",
          project_config_path: "/tmp/adapters.project.json",
          user_config: { version: 1, allow_nondeterministic: false, tools: {} },
          project_versions: {},
          allow_nondeterministic: false,
          ignored_project_settings: [],
        });
      }
      if (cmd === "project_set_photometric") {
        const next = makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }], true);
        next.project.photometric = {
          ...next.project.photometric,
          ...(args?.settings ?? {}),
        };
        return Promise.resolve(next);
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    // The Plugins & Adapters panel lives in its Tools ▸ AuraStitch
    // dialog (the Preferences interim "AuraStitch extras" section retired).
    fireEvent.click(screen.getByRole("button", { name: "Tools" }));
    fireEvent.click(await screen.findByRole("button", { name: "AuraStitch" }));
    fireEvent.click(await screen.findByRole("button", { name: "Plugins & Adapters" }));

    fireEvent.change(await screen.findByLabelText("Blend adapter"), {
      target: { value: "blend:external" },
    });

    expect(await screen.findByText("Confirm adapter switch")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Switch" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("project_set_photometric", {
        settings: expect.objectContaining({ blend: "blend:external" }),
      });
    });
  });

  it("keeps cache action row wrap-friendly for long strings", async () => {
    invokeMock.mockImplementation((cmd: string, args?: any) => {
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
      if (cmd === "project_get") return Promise.resolve(makeState([]));
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "settings_set_preferences")
        return Promise.resolve({ version: 1, preferences: args?.preferences });
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    await openSettings();

    const refresh = await screen.findByRole("button", { name: "Refresh cache" });
    expect(refresh.parentElement).toHaveClass("flex", "flex-wrap");
  });

  it("renders key main-app chrome in pseudo-locale", async () => {
    const state = makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]);
    state.preferences.language = "pseudo";
    state.preferences.ui_mode = "simple";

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
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "settings_set_preferences")
        return Promise.resolve({ version: 1, preferences: args?.preferences });
      if (cmd === "image_dimensions") return Promise.resolve({ width: 10, height: 10 });
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();

    expect((await screen.findAllByText(/\[\[/)).length).toBeGreaterThan(0);
    // Sidebar aria-labels interpolate the plain panel label into the
    // pseudo-locale template; the panel heading pseudoizes the label itself.
    fireEvent.click(
      screen.getAllByRole("button", { name: /OOpeen \[\[ Soouurcee IImaagees \]\] paaneel/ })[0],
    );
    expect(
      (await screen.findAllByRole("heading", { name: /Soouurcee IImaagees/ })).length,
    ).toBeGreaterThan(0);
  });

  it("can configure stereo settings with comfort warnings from Source Images", async () => {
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
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "project_set_stereo") {
        const s = makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }], true);
        s.project.stereo = args?.stereo;
        return Promise.resolve(s);
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    // Rig/stereo controls live in the Project Settings panel's
    // "AuraStitch extras" section.
    fireEvent.click(await screen.findByRole("button", { name: "Open Project Settings panel" }));
    fireEvent.click(await screen.findByText("AuraStitch extras"));
    fireEvent.click(await screen.findByLabelText("stereo-enabled"));
    fireEvent.change(screen.getByLabelText("stereo-baseline-mm"), { target: { value: "120" } });

    expect(await screen.findByText(/larger than a typical comfortable IPD/i)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Apply stereo settings" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("project_set_stereo", {
        stereo: expect.objectContaining({
          enabled: true,
          baseline_m: 0.12,
          left_slot_id: "left",
          right_slot_id: "right",
          lock_seams_across_eyes: true,
        }),
      });
    });
  });

  it("opens dropped project files in a new window", async () => {
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "project_get") return Promise.resolve(makeState([]));
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(makeState([]));
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "app_plan_open_paths") {
        return Promise.resolve({
          image_paths: [],
          project_paths: ["/tmp/project.json"],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      }
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    renderApp();
    fireEvent.drop(await screen.findByLabelText("app-drop-target"), {
      dataTransfer: { files: [fileWithPath("project.json", "/tmp/project.json")] },
    });

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("app_open_path_in_new_window", {
        path: "/tmp/project.json",
      });
    });
    expect(invokeMock.mock.calls.some((c) => c[0] === "project_add_images")).toBe(false);
  });

  it("opens Batch Center when a batch list is dropped", async () => {
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "project_get") return Promise.resolve(makeState([]));
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(makeState([]));
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "app_plan_open_paths") {
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [
            {
              path: "/tmp/batch_state.json",
              total_jobs: 4,
              pending_jobs: 2,
              running_jobs: 1,
              done_jobs: 1,
              failed_jobs: 0,
              recovery_note: null,
            },
          ],
          unsupported_paths: [],
          errors: [],
        });
      }
      if (cmd === "batch_list_get") {
        return Promise.resolve({
          path: "/tmp/batch_state.json",
          total_jobs: 4,
          pending_jobs: 2,
          running_jobs: 1,
          done_jobs: 1,
          failed_jobs: 0,
          recovery_note: null,
          jobs: [
            {
              id: "job-1",
              project_path: "/tmp/p0.json",
              output_dir: "/tmp/out0",
              status: "pending",
              attempts: 0,
              last_error: null,
              started_at: null,
              finished_at: null,
            },
          ],
        });
      }
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    renderApp();
    fireEvent.drop(await screen.findByLabelText("app-drop-target"), {
      dataTransfer: { files: [fileWithPath("batch_state.json", "/tmp/batch_state.json")] },
    });

    await waitFor(() =>
      expect(localStorage.getItem("aurastitch.tab.untitled")).toBe("batch_stitcher"),
    );
    await waitFor(() => expect(screen.queryByLabelText("batch-drop-summary")).toBeNull());
  });

  it("keeps valid dropped batch lists visible while surfacing invalid-list errors", async () => {
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "project_get") return Promise.resolve(makeState([]));
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(makeState([]));
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "app_plan_open_paths") {
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [
            {
              path: "/tmp/a.batch.json",
              total_jobs: 2,
              pending_jobs: 2,
              running_jobs: 0,
              done_jobs: 0,
              failed_jobs: 0,
              recovery_note: null,
            },
            {
              path: "/tmp/b.batch.json",
              total_jobs: 1,
              pending_jobs: 0,
              running_jobs: 0,
              done_jobs: 1,
              failed_jobs: 0,
              recovery_note: "Recovered newer temp batch-state snapshot.",
            },
          ],
          unsupported_paths: [],
          errors: [
            "read /tmp/broken.batch.json: parse batch state (primary): expected value at line 1 column 3",
          ],
        });
      }
      if (cmd === "batch_list_get") {
        if (args?.path === "/tmp/a.batch.json") {
          return Promise.resolve({
            path: "/tmp/a.batch.json",
            total_jobs: 2,
            pending_jobs: 2,
            running_jobs: 0,
            done_jobs: 0,
            failed_jobs: 0,
            recovery_note: null,
            jobs: [],
          });
        }
        return Promise.resolve({
          path: "/tmp/b.batch.json",
          total_jobs: 1,
          pending_jobs: 0,
          running_jobs: 0,
          done_jobs: 1,
          failed_jobs: 0,
          recovery_note: "Recovered newer temp batch-state snapshot.",
          jobs: [],
        });
      }
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    renderApp();
    fireEvent.drop(await screen.findByLabelText("app-drop-target"), {
      dataTransfer: {
        files: [
          fileWithPath("a.batch.json", "/tmp/a.batch.json"),
          fileWithPath("b.batch.json", "/tmp/b.batch.json"),
        ],
      },
    });

    await waitFor(() =>
      expect(localStorage.getItem("aurastitch.tab.untitled")).toBe("batch_stitcher"),
    );
    await waitFor(() => expect(screen.queryByLabelText("batch-drop-summary")).toBeNull());
    expect(
      await screen.findByText(/Recovered newer temp batch-state snapshot/),
    ).toBeInTheDocument();
    expect(await screen.findByText(/broken\.batch\.json/)).toBeInTheDocument();
  });

  it("opens Batch Center from recent batch-list entries", async () => {
    const state = makeState([]);
    state.recent_files = [{ path: "/tmp/recent.batch.json", kind: "batch_list" }];
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "project_get") return Promise.resolve(state);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(state);
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "app_plan_open_paths")
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      if (cmd === "batch_list_get") {
        return Promise.resolve({
          path: "/tmp/recent.batch.json",
          total_jobs: 1,
          pending_jobs: 1,
          running_jobs: 0,
          done_jobs: 0,
          failed_jobs: 0,
          recovery_note: null,
          jobs: [],
        });
      }
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    renderApp();
    fireEvent.click(screen.getByRole("button", { name: "File" }));
    fireEvent.mouseEnter(await screen.findByRole("button", { name: "Open Recent" }));
    fireEvent.click(await screen.findByRole("button", { name: "Recent Projects..." }));

    fireEvent.click(await screen.findByText("/tmp/recent.batch.json"));
    await waitFor(() =>
      expect(localStorage.getItem("aurastitch.tab.untitled")).toBe("batch_stitcher"),
    );
  });
});
