import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vite-plus/test";
import { invokeMock, makeState, renderApp } from "./test/appTestHarness";

/**
 * Editor coverage: the old embedded editor
 * chrome retired with the Exposure interim host; its live IPC contracts now
 * live in the Panorama Editor window (projection + auto-crop + numerical
 * transform) and the Crop panel (crop reset). The renderer/interaction layer
 * is covered by PeCanvas.interactions.test.tsx.
 */
describe("App (editor commands: PE window + Crop panel)", () => {
  it("switches projection and auto-crops from the Panorama Editor window", async () => {
    const baseState = makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }], false);
    const previewPng =
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR4nGNgYAAAAAMAASsJTYQAAAAASUVORK5CYII="; // 1x1 png

    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(baseState);
      if (cmd === "app_plan_open_paths")
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      if (cmd === "project_get") return Promise.resolve(baseState);
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "editor_render_preview") {
        return Promise.resolve({ png_base64: previewPng, width: 1, height: 1 });
      }
      if (cmd === "editor_get_render_extras") return Promise.resolve({ gains: null, seam: null });
      if (cmd === "editor_set_projection") {
        const s = JSON.parse(JSON.stringify(baseState));
        s.project.editor.projection = args?.projection ?? "cylindrical";
        return Promise.resolve(s);
      }
      if (cmd === "editor_auto_crop") return Promise.resolve(baseState);
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    renderApp();

    // Open the Panorama Editor window (the editor surface).
    fireEvent.click(await screen.findByRole("button", { name: "Panorama Editor" }));
    const peWindow = await screen.findByTestId("panorama-editor-window");

    // Projection section: switch to Cylindrical.
    fireEvent.click(within(peWindow).getByTestId("pe-section-projection"));
    const projection = await within(peWindow).findByRole("combobox");
    fireEvent.change(projection, { target: { value: "cylindrical" } });
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("editor_set_projection", {
        projection: "cylindrical",
      });
    });

    // PE toolbar: auto crop (fit the crop rect to the content).
    fireEvent.click(within(peWindow).getByTitle("Fit the crop rectangle to the panorama content."));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("editor_auto_crop");
    });
  });

  it("applies a numerical transform (yaw) through the PE section", async () => {
    const baseState = makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }], false);
    const previewPng =
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR4nGNgYAAAAAMAASsJTYQAAAAASUVORK5CYII=";

    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(baseState);
      if (cmd === "app_plan_open_paths")
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      if (cmd === "project_get") return Promise.resolve(baseState);
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "editor_render_preview") {
        return Promise.resolve({ png_base64: previewPng, width: 1, height: 1 });
      }
      if (cmd === "editor_get_render_extras") return Promise.resolve({ gains: null, seam: null });
      if (cmd === "editor_set_rotation") {
        const s = JSON.parse(JSON.stringify(baseState));
        s.project.editor.global_yaw_deg = args?.yaw_deg ?? 0;
        return Promise.resolve(s);
      }
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    renderApp();

    fireEvent.click(await screen.findByRole("button", { name: "Panorama Editor" }));
    const peWindow = await screen.findByTestId("panorama-editor-window");

    // Numerical transform section: shift the panorama by 5° yaw.
    // The testid marks the section header; the body opens below it.
    fireEvent.click(within(peWindow).getByTestId("pe-section-numerical_transform"));
    const numberFields = await within(peWindow).findAllByRole("textbox");
    const yawField = numberFields[0] as HTMLInputElement;
    fireEvent.change(yawField, { target: { value: "5" } });
    fireEvent.keyDown(yawField, { key: "Enter" });
    fireEvent.click(await within(peWindow).findByRole("button", { name: "Apply" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith(
        "editor_set_rotation",
        expect.objectContaining({ yaw_deg: 5 }),
      );
    });
  });
});
