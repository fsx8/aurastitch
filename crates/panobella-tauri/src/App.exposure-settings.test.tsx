import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vite-plus/test";
import { invokeMock, makeState, renderApp } from "./test/appTestHarness";

/**
 * Per-image checklist: the Exposure settings dialog's Images
 * column is backed by `photometric.excluded_images` — unchecking an image
 * holds it out of the exposure solve (identity gain, no influence on the
 * other images' solved gains) and persists through project_set_photometric.
 */
describe("App exposure settings dialog", () => {
  it("persists unchecked images as photometric exclusions via project_set_photometric", async () => {
    const state = makeState([
      { path: "/abs/a.png", enabled: true },
      { path: "/abs/b.png", enabled: true },
      { path: "/abs/c.png", enabled: true },
    ]);
    state.project.lens_groups = [];
    state.project.photometric = {
      exposure_comp: "on",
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
    };

    let savedExclusions: number[] | null | undefined;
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
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "project_set_photometric") {
        savedExclusions = args.settings.excluded_images;
        state.project.photometric = args.settings;
        return Promise.resolve(state);
      }
      if (cmd === "project_set_optimize") return Promise.resolve(state);
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();

    fireEvent.click(await screen.findByRole("button", { name: /Exposure panel/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Settings…" }));

    const dialog = await screen.findByTestId("exposure-settings-dialog");
    expect(dialog).toBeInTheDocument();

    // All images start checked (participating).
    const first = screen.getByRole("checkbox", { name: "Optimize exposure of image 1" });
    expect(first).toBeChecked();
    const third = screen.getByRole("checkbox", { name: "Optimize exposure of image 3" });
    expect(third).toBeChecked();

    // Hold image 3 out of the solve.
    fireEvent.click(third);
    expect(third).not.toBeChecked();

    fireEvent.click(screen.getByRole("button", { name: "OK" }));

    await waitFor(() => {
      expect(savedExclusions).toEqual([2]);
    });
  });
});
