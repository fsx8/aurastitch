import { screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vite-plus/test";
import { invokeMock, makeState, renderApp } from "./test/appTestHarness";

describe("App shell chassis", () => {
  it("boots into the static sidebar and disables image panels without images", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(makeState([]));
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
      if (cmd === "project_get") return Promise.resolve(makeState([]));
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();

    const nav = await screen.findByRole("navigation", { name: "Panels" });
    expect(nav).toBeInTheDocument();

    // The fixed panel order (added Mask after Crop,
    // where it is expected).
    const labels = [
      "Project Assistant",
      "Source Images",
      "Lens Settings",
      "Crop",
      "Mask",
      "Image Parameters",
      "Control Points",
      "Optimizer",
      "Exposure",
      "Project Settings",
      "Preview",
      "Metadata",
      "Create Panorama",
    ];
    const rendered = Array.from(nav.querySelectorAll("button.pt-sidebar-item")).map(
      (button) => button.textContent,
    );
    expect(rendered).toEqual(labels);

    // Bottom-left collapse chevron.
    expect(screen.getByRole("button", { name: "Hide sidebar" })).toHaveTextContent("«");

    // Panels that need images are disabled while the project has none.
    expect(screen.getByRole("button", { name: "Open Source Images panel" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Open Crop panel" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Open Mask panel" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Open Project Settings panel" })).toBeEnabled();

    // The interim landing surface is the Project Assistant panel header.
    expect(await screen.findByRole("heading", { name: "Project Assistant" })).toBeInTheDocument();
  });

  it("marks the OS window title dirty while the project has unsaved changes", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session")
        return Promise.resolve(makeState([{ path: "/abs/a.png" }], true));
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
      if (cmd === "project_get") return Promise.resolve(makeState([{ path: "/abs/a.png" }], true));
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "jobs_list") return Promise.resolve([]);
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();

    await screen.findByRole("navigation", { name: "Panels" });
    await waitFor(() => {
      expect(document.title.startsWith("* ")).toBe(true);
      expect(document.title).toContain("AuraStitch");
    });
  });
});
