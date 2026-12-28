import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vite-plus/test";
import { projectUiStateStorageKey } from "./app/projectUiState";
import { invokeMock, makeState, renderApp } from "./test/appTestHarness";

/**
 * The Create Panorama panel replaces the older export
 * workspace. This suite pins the output format contract: the dropdown
 * carries exactly the audited entries (PNG + the legacy QTVR sidecar), the
 * "Settings:" line is the read-only engine summary, "Individual layers" is a
 * live toggle routed through job_start_create's individual_layers argument
 * (layers bundle written by the shared CLI/desktop writer), and the legacy
 * QTVR constraint warns on non-2:1-spherical projects instead of failing
 * silently later.
 */
describe("App Create Panorama panel (format audit)", () => {
  it("ships only the audited format entries and warns on the QTVR 2:1 constraint", async () => {
    const state = makeState([
      { path: "/abs/a.png", enabled: true },
      { path: "/abs/b.png", enabled: true },
    ]);
    state.project_path = "/tmp/export-demo.aurastitch.json";
    state.project.editor.projection = "rectilinear";
    state.project.editor.output_width = 1800;
    state.project.editor.output_height = 1200;
    localStorage.setItem(
      projectUiStateStorageKey(state.project_path),
      JSON.stringify({ export: { legacy_qtvr: true } }),
    );
    localStorage.setItem("aurastitch.tab.untitled", "create_panorama");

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
    await screen.findByRole("heading", { name: "Create Panorama" });

    // The main
    // output honors PNG/JPEG/TIFF/EXR plus JPEG XL (8/16-bit) / JPEG 2000
    // (JXL needs the optional jxl-encode feature and fails
    // with an actionable rebuild error without it) and Photoshop PSD/PSB as
    // separate choices; individual layers ship as a live
    // toggle.
    const format = await screen.findByRole("combobox", { name: "File format:" });
    const options = Array.from(format.querySelectorAll("option")).map(
      (option) => option.textContent,
    );
    expect(options).toEqual([
      "PNG (.png)",
      "PNG 16-bit (.png)",
      "JPEG (.jpg)",
      "TIFF (.tif)",
      "EXR (.exr)",
      "JPEG XL (.jxl)",
      "JPEG XL 16-bit (.jxl)",
      "JPEG 2000 (.jp2)",
      "Photoshop (.psd)",
      "Photoshop large document (.psb)",
      "Legacy QTVR sidecar (.mov)",
    ]);
    // The persisted legacy_qtvr preference selects the sidecar entry…
    expect((format as HTMLSelectElement).value).toBe("qtvr_legacy");
    // …and the 2:1-spherical constraint warns up front (engine validation).
    expect(screen.getByTestId("qtvr-unsupported-warning")).toHaveTextContent(
      "Legacy QTVR sidecars require spherical 2:1 equirectangular output",
    );

    // Engine summary + the now-live layers toggle (default off).
    expect(
      screen.getByText("8 bits/channel, sidecars .equirect.jpg / .qtvr.mov, sRGB"),
    ).toBeInTheDocument();
    const layers = screen.getByRole("checkbox", { name: "Individual layers" });
    expect(layers).toBeEnabled();
    expect(layers).not.toBeChecked();
    expect(screen.getByRole("button", { name: "Create Panorama" })).toBeEnabled();
  });

  it("passes the picked output path and QTVR preference to the create job", async () => {
    const state = makeState([
      { path: "/abs/a.png", enabled: true },
      { path: "/abs/b.png", enabled: true },
    ]);
    state.project_path = "/tmp/create-demo.aurastitch.json";
    state.project.editor.projection = "spherical";
    state.project.editor.output_width = 2048;
    state.project.editor.output_height = 1024;
    localStorage.setItem("aurastitch.tab.untitled", "create_panorama");
    localStorage.setItem("aurastitch.tab./tmp/create-demo.aurastitch.json", "create_panorama");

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
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "job_start_create") {
        expect(args).toEqual({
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
        return Promise.resolve("job-1");
      }
      if (cmd === "project_set_output_color_profiles") {
        state.project.output = { ...(state.project.output ?? {}), ldr_profile: args.ldr_profile };
        return Promise.resolve(state);
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    await screen.findByRole("heading", { name: "Create Panorama" });

    const format = await screen.findByRole("combobox", { name: "File format:" });
    fireEvent.change(format, { target: { value: "qtvr_legacy" } });
    expect(screen.queryByTestId("qtvr-unsupported-warning")).not.toBeInTheDocument();

    // The color-space dropdown writes the LDR output profile.
    fireEvent.change(await screen.findByRole("combobox", { name: "Output color space:" }), {
      target: { value: "display_p3" },
    });
    expect(invokeMock).toHaveBeenCalledWith("project_set_output_color_profiles", {
      ldr_profile: "display_p3",
      hdr_profile: null,
    });

    // Enabling "Individual layers" routes the toggle into the create job.
    fireEvent.click(screen.getByRole("checkbox", { name: "Individual layers" }));

    fireEvent.click(screen.getByRole("button", { name: "Create Panorama" }));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(invokeMock).toHaveBeenCalledWith("job_start_create", {
      out_path: null,
      qtvr_legacy: true,
      format: "jpeg",
      individual_layers: true,
      format_options: {
        jpeg_quality: 95,
        jpeg_chroma: "444",
        tiff_bit_depth: 8,
        tiff_compression: "zip",
      },
    });
  });

  it("sends an explicit dither choice through format_options and omits the default", async () => {
    const state = makeState([
      { path: "/abs/a.png", enabled: true },
      { path: "/abs/b.png", enabled: true },
    ]);
    state.project_path = "/tmp/dither-demo.aurastitch.json";
    state.project.editor.projection = "spherical";
    state.project.editor.output_width = 2048;
    state.project.editor.output_height = 1024;
    localStorage.setItem("aurastitch.tab.untitled", "create_panorama");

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
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "job_start_create") return Promise.resolve("job-1");
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    await screen.findByRole("heading", { name: "Create Panorama" });

    // The Advanced dither dropdown defaults to "Default" (the project's
    // output.dither governs; the engine's format_options field is omitted).
    const dither = await screen.findByRole("combobox", { name: "Dithering:" });
    expect((dither as HTMLSelectElement).value).toBe("default");
    expect(screen.getByText("8 bits/channel, JPEG quality 95 (4:4:4), sRGB")).toBeInTheDocument();

    // An explicit choice updates the Settings summary…
    fireEvent.change(dither, { target: { value: "ordered" } });
    expect(
      screen.getByText("8 bits/channel, JPEG quality 95 (4:4:4), sRGB, ordered dither"),
    ).toBeInTheDocument();

    // …and rides the validated format_options intake on the create job.
    fireEvent.click(screen.getByRole("button", { name: "Create Panorama" }));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(invokeMock).toHaveBeenCalledWith(
      "job_start_create",
      expect.objectContaining({
        format_options: {
          jpeg_quality: 95,
          jpeg_chroma: "444",
          tiff_bit_depth: 8,
          tiff_compression: "zip",
          dither: "ordered",
        },
      }),
    );

    // Switching to explicit off ("None") sends off, not an omission.
    fireEvent.change(dither, { target: { value: "none" } });
    fireEvent.click(screen.getByRole("button", { name: "Create Panorama" }));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(invokeMock).toHaveBeenCalledWith(
      "job_start_create",
      expect.objectContaining({
        format_options: expect.objectContaining({ dither: "none" }),
      }),
    );
  });

  it("gates Exposure planes to TIFF output and persists the toggle on the project", async () => {
    // The LDR "Exposure planes" checkbox: TIFF-family only (disabled otherwise),
    // persisted as `output.blend_planes` on the project; the create job writes
    // one full-canvas 8-bit TIFF per exposure group when enabled.
    const state = makeState([
      { path: "/abs/a.png", enabled: true },
      { path: "/abs/b.png", enabled: true },
    ]);
    state.project_path = "/tmp/blend-planes-demo.aurastitch.json";
    state.project.editor.projection = "spherical";
    state.project.editor.output_width = 2048;
    state.project.editor.output_height = 1024;
    state.project.output = { format: "png", colorspace: "srgb", input_assume: "srgb" };
    localStorage.setItem("aurastitch.tab.untitled", "create_panorama");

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
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "job_start_create") return Promise.resolve("job-1");
      if (cmd === "project_set_output_blend_planes") {
        state.project.output = { ...(state.project.output ?? {}), blend_planes: args.enabled };
        // The backend answers with a fresh object, never the previous one.
        return Promise.resolve(structuredClone(state));
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    await screen.findByRole("heading", { name: "Create Panorama" });

    // Default format (PNG): off and disabled (TIFF-only gate).
    const planes = await screen.findByRole("checkbox", { name: "Exposure planes" });
    expect(planes).toBeDisabled();
    expect(planes).not.toBeChecked();

    // TIFF output unlocks the toggle.
    const format = await screen.findByRole("combobox", { name: "File format:" });
    fireEvent.change(format, { target: { value: "tiff" } });
    expect(planes).toBeEnabled();

    // Exposure planes + Individual layers: the tooltip surfaces that the planes
    // also land in the layers bundle as named template layers
    // ("Exposure 1", ...).
    expect(planes.closest("label")?.getAttribute("title")).toContain(
      "layers bundle as named layers",
    );

    // Enabling persists on the project (the checkbox follows the project).
    fireEvent.click(planes);
    await waitFor(() => expect(planes).toBeChecked());
    expect(invokeMock).toHaveBeenCalledWith("project_set_output_blend_planes", { enabled: true });

    // Back to a non-TIFF format: disabled again, persisted flag retained.
    fireEvent.change(format, { target: { value: "png" } });
    expect(planes).toBeDisabled();
    expect(planes).toBeChecked();
  });
});
