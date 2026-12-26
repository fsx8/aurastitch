import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vite-plus/test";
import { invokeMock, makeState, renderApp } from "./test/appTestHarness";
import { defaultOptimizeDraft } from "./workbench/panels/exposure/photometric/utils";

describe("App photometric tab", () => {
  it("resyncs photometric drafts after backend updates", async () => {
    const initialState = makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]);
    initialState.project.lens_groups = [];
    initialState.project.photometric = {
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
    };
    initialState.project.optimize = defaultOptimizeDraft();

    const autoDetectedState = structuredClone(initialState);
    autoDetectedState.project.photometric = {
      ...autoDetectedState.project.photometric,
      wb_kelvin: 7200,
    };

    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target") {
        return Promise.resolve(null);
      }
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(initialState);
      if (cmd === "app_plan_open_paths") {
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      }
      if (cmd === "project_get") return Promise.resolve(initialState);
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "cache_stats") {
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      }
      if (cmd === "project_auto_detect_brackets") return Promise.resolve(autoDetectedState);
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();

    // The refine chips retired; the Exposure panel's interim host
    // mounts the photometric tools directly (the panel lands in E6).
    fireEvent.click(await screen.findByRole("button", { name: /Exposure panel/ }));

    // The photometric tools live under the "AuraStitch extras" disclosure
    // (now a real accessible button — ux-review a11y fix): open it first.
    fireEvent.click(await screen.findByRole("button", { name: "AuraStitch extras" }));

    const kelvinInput = (await screen.findByLabelText("Temperature (Kelvin)")) as HTMLInputElement;
    expect(kelvinInput.value).toBe("5500");

    fireEvent.click(screen.getByRole("button", { name: "Auto-detect Brackets" }));

    await waitFor(() => {
      expect(kelvinInput.value).toBe("7200");
    });
  });
});
