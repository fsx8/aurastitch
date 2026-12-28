import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vite-plus/test";
import { fileWithPath, invokeMock, makeState, renderApp } from "./test/appTestHarness";

describe("App (shell / source images)", () => {
  it("boots in Setup and can load images, align, and export", async () => {
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(makeState([]));
      if (cmd === "app_plan_open_paths") {
        return Promise.resolve({
          image_paths: args?.paths ?? [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      }
      if (cmd === "project_get") return Promise.resolve(makeState([]));
      if (cmd === "recipes_list_builtin") {
        return Promise.resolve([
          {
            id: "fast_preview",
            name: "Fast preview",
            description: "Speed-first settings",
            app_version_min: "0.1.0",
            explanation_md: "test recipe",
          },
        ]);
      }
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "project_add_images") {
        return Promise.resolve(makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }], true));
      }
      if (cmd === "job_start_align") return Promise.resolve("job-align-1");
      if (cmd === "job_start_create") return Promise.resolve("job-create-1");
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    renderApp();

    // The Project Assistant is the 3-step wizard.
    expect(await screen.findByRole("heading", { name: "Project Assistant" })).toBeInTheDocument();
    expect(screen.getByText("Source images")).toBeInTheDocument();
    expect(screen.getByText("Lens and framing")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Create panorama…" })).toBeInTheDocument();

    // Drop on the shell root still imports source files (E1 shell-level drop).
    const shellRoot = screen.getByLabelText("app-drop-target");
    fireEvent.drop(shellRoot, {
      dataTransfer: {
        files: [fileWithPath("a.png", "/abs/a.png"), fileWithPath("b.png", "/abs/b.png")],
      },
    });

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("project_add_images", {
        paths: ["/abs/a.png", "/abs/b.png"],
        keep_existing_alignment: false,
      });
    });

    expect(await screen.findByRole("heading", { name: "Source Images" })).toBeInTheDocument();

    // Pre-align warped thumbnails: panel thumbs fetch through
    // image_render_warped_thumb first (the backend falls back to a
    // lens-assumption pose when no solution exists), then fall back to the
    // unwarped preview on failure.
    await waitFor(() => {
      const warpedCall = invokeMock.mock.calls.some((c) => c[0] === "image_render_warped_thumb");
      expect(warpedCall).toBe(true);
    });

    // Alignment routes through the toolbar's Align command (workflow.align).
    fireEvent.click(screen.getByRole("button", { name: "Align Project" }));

    await waitFor(() => {
      const called = invokeMock.mock.calls.some((c) => c[0] === "job_start_align");
      expect(called).toBe(true);
    });

    fireEvent.click(screen.getByRole("button", { name: "Open Create Panorama panel" }));
    // The Create panel's primary button runs the create job.
    fireEvent.click(await screen.findByRole("button", { name: "Create Panorama" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("job_start_create", {
        out_path: null,
        qtvr_legacy: false,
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

  it("prompts before importing more images into an existing project", async () => {
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session")
        return Promise.resolve(makeState([{ path: "/abs/existing.png" }]));
      if (cmd === "app_plan_open_paths")
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      if (cmd === "project_get") return Promise.resolve(makeState([{ path: "/abs/existing.png" }]));
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "project_add_images") {
        return Promise.resolve(
          makeState([{ path: "/abs/existing.png" }, { path: "/abs/new.png" }], true),
        );
      }
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    renderApp();

    expect(await screen.findByRole("heading", { name: "Project Assistant" })).toBeInTheDocument();
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Open Source Images panel" })).not.toBeDisabled();
    });

    // "Add more images" routes through the shared add-images flow
    // (file picker, then the paths textarea fallback in tests).
    fireEvent.click(screen.getByRole("button", { name: "Add photos" }));
    const pathsInput = await screen.findByLabelText("Image paths");
    fireEvent.change(pathsInput, {
      target: { value: "/abs/new.png" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Add" }));

    expect(await screen.findByText("Keep existing alignment?")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Keep alignment" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("project_add_images", {
        paths: ["/abs/new.png"],
        keep_existing_alignment: true,
      });
    });
  });

  it("can toggle enabled on a source image", async () => {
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
      if (cmd === "project_set_image_enabled") {
        const enabled = !!args?.enabled;
        const id = Number(args?.image_id);
        const imgs = [
          { path: "/abs/a.png", enabled: id === 0 ? enabled : true },
          { path: "/abs/b.png", enabled: id === 1 ? enabled : true },
        ];
        return Promise.resolve(makeState(imgs, true));
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    expect(await screen.findByRole("heading", { name: "Project Assistant" })).toBeInTheDocument();

    // The include flag lives in the Preview panel's include list
    // and maps onto project_set_image_enabled.
    fireEvent.click(screen.getByRole("button", { name: "Open Preview panel" }));
    const include0 = (await screen.findByLabelText("a.png")) as HTMLInputElement;
    expect(include0.checked).toBe(true);

    fireEvent.click(include0);
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("project_set_image_enabled", {
        image_id: 0,
        enabled: false,
      });
    });
  });

  it("shows camera metadata provenance and applies image overrides", async () => {
    const state = makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]);
    state.project.images[0].lens_group_id = "lg0";
    state.project.images[0].exif = {
      make_name: "Sony",
      model_name: "ILCE-7RM5",
      lens_model: "FE 24-70mm F2.8 GM II",
      sensor_width_mm: 35.7,
      sensor_height_mm: 23.8,
      focal_length_mm: 24,
      focal_length_35mm: 24.3,
      orientation: 1,
      capture_time: "2026-03-08T10:11:12Z",
      provenance: {
        make_name: "database",
        model_name: "database",
        lens_model: "exif",
        sensor_width_mm: "database",
        focal_length_mm: "exif",
        capture_time: "xmp",
        orientation: "exif",
      },
      matched_camera_sensor_db: { stable_id: "sony-ilce-7rm5", payload_hash: "abc" },
      issues: [
        {
          path: "/abs/a.png",
          field: "capture_time",
          source: "xmp",
          message: "/abs/a.png: malformed capture_time",
        },
      ],
    };
    state.project.images[0].source_metadata = {
      make_name: "Sony Corporation",
      model_name: "ILCE-7RM5",
      lens_model: "FE 24-70mm F2.8 GM II",
      sensor_width_mm: null,
      sensor_height_mm: null,
      focal_length_mm: 24,
      focal_length_35mm: 24,
      orientation: 1,
      capture_time: "2026-03-08T10:11:12Z",
    };
    state.project.metadata_placement = {
      enabled: true,
      already_positioned_mode: "auto",
      detected_already_positioned: true,
      detection_reason:
        "Detected already-positioned drone set from 4 metadata-tagged images (yaw span 80.0deg)",
      images: {
        0: {
          enabled: true,
          prior: {
            image_idx: 0,
            yaw_deg: 12,
            pitch_deg: -3,
            roll_deg: 1,
            confidence: 0.9,
            source_kind: "drone",
            tags_used: ["drone-dji:GimbalYawDegree", "drone-dji:GimbalPitchDegree"],
          },
          warning: null,
        },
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
      if (cmd === "image_dimensions") return Promise.resolve({ width: 4000, height: 2000 });
      if (cmd === "project_set_image_camera_override") {
        expect(args?.image_ids).toEqual([0]);
        expect(args?.override_value).toEqual({
          camera_make: "Custom",
          camera_model: "ProtoCam",
          lens_name: "Manual Lens",
          sensor_width_mm: 44,
          sensor_height_mm: 33,
        });
        const next = structuredClone(state);
        next.project.images[0].camera_metadata_override = args.override_value;
        return Promise.resolve(next);
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    expect(await screen.findByRole("heading", { name: "Project Assistant" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Open Source Images panel" }));

    // Rows select by click; the AuraStitch extras host the provenance
    // and override tools.
    fireEvent.click(await screen.findByTestId("source-images-panel"));
    fireEvent.click(document.querySelector('tr[data-image-id="0"]')!);
    fireEvent.click(screen.getByText("AuraStitch extras").closest("button")!);

    expect(await screen.findByText(/Camera: Sony ILCE-7RM5/)).toBeInTheDocument();
    expect(screen.getByText(/make database, model database/)).toBeInTheDocument();
    expect(screen.getByText(/DB match: sony-ilce-7rm5/)).toBeInTheDocument();
    expect(screen.getByText(/malformed capture_time/)).toBeInTheDocument();
    expect(screen.getByText(/Detected already-positioned drone set/)).toBeInTheDocument();
    expect(
      screen.getByText(/tags drone-dji:GimbalYawDegree, drone-dji:GimbalPitchDegree/),
    ).toBeInTheDocument();
    fireEvent.click(screen.getAllByRole("button", { name: "Explain" })[0]);
    expect(await screen.findByText(/Raw: Sony Corporation ILCE-7RM5/)).toBeInTheDocument();
    expect(screen.getByText(/abc/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Close dialog" }));

    fireEvent.click(screen.getByRole("button", { name: "Adjust selected" }));
    fireEvent.click(screen.getByRole("button", { name: "Image override..." }));

    fireEvent.change(await screen.findByLabelText("Camera make"), { target: { value: "Custom" } });
    fireEvent.change(screen.getByLabelText("Camera model"), { target: { value: "ProtoCam" } });
    fireEvent.change(screen.getByLabelText("Lens name"), { target: { value: "Manual Lens" } });
    fireEvent.change(screen.getByLabelText("Sensor width (mm)"), { target: { value: "44" } });
    fireEvent.change(screen.getByLabelText("Sensor height (mm)"), { target: { value: "33" } });
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));

    await waitFor(() => {
      const called = invokeMock.mock.calls.some(
        (c) => c[0] === "project_set_image_camera_override",
      );
      expect(called).toBe(true);
    });
  });

  it("filters metadata rows and supports bulk overrides", async () => {
    const state = makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]);
    state.project.images[0].exif = {
      make_name: "Sony",
      model_name: "ILCE-7RM5",
      lens_model: "FE 24-70mm",
      sensor_width_mm: 35.7,
      sensor_height_mm: 23.8,
      focal_length_mm: 24,
      provenance: {
        make_name: "database",
        model_name: "database",
        lens_model: "exif",
        sensor_width_mm: "database",
        sensor_height_mm: "database",
        focal_length_mm: "exif",
      },
      matched_camera_sensor_db: { stable_id: "sony-ilce-7rm5", payload_hash: "hash0" },
      issues: [],
    };
    state.project.images[0].lens_group_id = "lg0";
    state.project.images[1].camera_metadata_override = {
      camera_make: "Manual",
      camera_model: null,
      lens_name: null,
      sensor_width_mm: null,
      sensor_height_mm: null,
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
      if (cmd === "image_dimensions") return Promise.resolve({ width: 4000, height: 2000 });
      if (cmd === "project_set_image_camera_override") {
        expect(args?.image_ids).toEqual([0, 1]);
        expect(args?.override_value?.camera_make).toBe("BulkCam");
        return Promise.resolve(state);
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    expect(await screen.findByRole("heading", { name: "Project Assistant" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Open Source Images panel" }));
    fireEvent.click(await screen.findByTestId("source-images-panel"));
    fireEvent.click(screen.getByText("AuraStitch extras").closest("button")!);
    expect(await screen.findByText(/Showing 2 \/ 2/)).toBeInTheDocument();
    fireEvent.click(screen.getByLabelText("DB matched"));
    expect(await screen.findByText(/Showing 1 \/ 2/)).toBeInTheDocument();
    expect(screen.getByText(/a\.png/)).toBeInTheDocument();
    fireEvent.click(screen.getByLabelText("DB matched"));
    fireEvent.click(screen.getByLabelText("Overridden"));
    expect(await screen.findByText(/Showing 1 \/ 2/)).toBeInTheDocument();
    expect(screen.getByText(/b\.png/)).toBeInTheDocument();
    fireEvent.click(screen.getByLabelText("Overridden"));
    fireEvent.click(screen.getByLabelText("Missing metadata"));
    expect(await screen.findByText(/Showing 1 \/ 2/)).toBeInTheDocument();
    expect(screen.getByText(/b\.png/)).toBeInTheDocument();
    fireEvent.click(screen.getByLabelText("Missing metadata"));

    // Row selection is click (single) / ctrl+click — the
    // table has no per-row checkboxes.
    fireEvent.click(document.querySelector('tr[data-image-id="0"]')!);
    fireEvent.click(document.querySelector('tr[data-image-id="1"]')!, { ctrlKey: true });
    fireEvent.click(screen.getByRole("button", { name: "Adjust selected" }));
    fireEvent.click(screen.getByRole("button", { name: "Selected overrides..." }));
    fireEvent.change(await screen.findByLabelText("Camera make"), { target: { value: "BulkCam" } });
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));

    await waitFor(() => {
      expect(invokeMock.mock.calls.some((c) => c[0] === "project_set_image_camera_override")).toBe(
        true,
      );
    });
  });

  it("can override metadata placement and force re-optimize from Source Images", async () => {
    const state = makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]);
    state.project.metadata_placement = {
      enabled: true,
      already_positioned_mode: "auto",
      detected_already_positioned: true,
      detection_reason:
        "Detected already-positioned drone set from 3 metadata-tagged images (yaw span 60.0deg)",
      images: {
        0: {
          enabled: true,
          prior: {
            image_idx: 0,
            yaw_deg: 5,
            pitch_deg: 0,
            roll_deg: 0,
            confidence: 0.88,
            source_kind: "drone",
            tags_used: ["drone-dji:GimbalYawDegree"],
          },
          warning: null,
        },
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
      if (cmd === "project_set_metadata_placement_project_enabled") {
        const next = structuredClone(state);
        next.project.metadata_placement.enabled = !!args?.enabled;
        return Promise.resolve(next);
      }
      if (cmd === "project_set_metadata_placement_already_positioned_mode") {
        const next = structuredClone(state);
        next.project.metadata_placement.already_positioned_mode = args?.mode;
        return Promise.resolve(next);
      }
      if (cmd === "project_set_metadata_placement_image_enabled") {
        const next = structuredClone(state);
        next.project.metadata_placement.images[0].enabled = !!args?.enabled;
        return Promise.resolve(next);
      }
      if (cmd === "job_start_align") return Promise.resolve("job-1");
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    expect(await screen.findByRole("heading", { name: "Project Assistant" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Open Source Images panel" }));
    fireEvent.click(await screen.findByTestId("source-images-panel"));
    fireEvent.click(document.querySelector('tr[data-image-id="0"]')!);
    fireEvent.click(screen.getByText("AuraStitch extras").closest("button")!);

    fireEvent.click(screen.getByRole("button", { name: "Disable project placement" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("project_set_metadata_placement_project_enabled", {
        enabled: false,
      });
    });

    fireEvent.change(screen.getByLabelText("metadata-already-positioned-mode"), {
      target: { value: "off" },
    });
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith(
        "project_set_metadata_placement_already_positioned_mode",
        { mode: "off" },
      );
    });

    fireEvent.click(screen.getByRole("button", { name: "Disable image placement" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("project_set_metadata_placement_image_enabled", {
        image_ids: [0],
        enabled: false,
      });
    });

    fireEvent.click(screen.getByRole("button", { name: "Force re-optimize" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("job_start_align", {
        dual_fisheye: false,
        fisheye_model: null,
      });
    });
  });

  it("can toggle metadata placement for the current selection", async () => {
    const state = makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]);
    state.project.metadata_placement = {
      enabled: true,
      already_positioned_mode: "auto",
      detected_already_positioned: false,
      detection_reason: null,
      images: {
        0: { enabled: true, prior: null, warning: null },
        1: { enabled: true, prior: null, warning: null },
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
      if (cmd === "project_set_metadata_placement_image_enabled") {
        expect(args?.image_ids).toEqual([0, 1]);
        expect(args?.enabled).toBe(false);
        return Promise.resolve(state);
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderApp();
    expect(await screen.findByRole("heading", { name: "Project Assistant" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Open Source Images panel" }));
    fireEvent.click(await screen.findByTestId("source-images-panel"));
    fireEvent.click(document.querySelector('tr[data-image-id="0"]')!);
    fireEvent.click(document.querySelector('tr[data-image-id="1"]')!, { ctrlKey: true });
    fireEvent.click(screen.getByText("AuraStitch extras").closest("button")!);
    fireEvent.click(screen.getByRole("button", { name: "Disable placement for selection" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("project_set_metadata_placement_image_enabled", {
        image_ids: [0, 1],
        enabled: false,
      });
    });
  });
});
