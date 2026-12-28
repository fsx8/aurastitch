import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { within } from "@testing-library/react";
import React from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const eventListeners = new Map<string, Array<() => void>>();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockImplementation(async (eventName: string, callback: () => void) => {
    const listeners = eventListeners.get(eventName) ?? [];
    listeners.push(callback);
    eventListeners.set(eventName, listeners);
    return () => {
      eventListeners.set(
        eventName,
        (eventListeners.get(eventName) ?? []).filter((entry) => entry !== callback),
      );
    };
  }),
}));

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: vi.fn(() => ({
    onMoved: vi.fn().mockResolvedValue(() => {}),
    onFocusChanged: vi.fn().mockResolvedValue(() => {}),
    onResized: vi.fn().mockResolvedValue(() => {}),
    onScaleChanged: vi.fn().mockResolvedValue(() => {}),
    onCloseRequested: vi.fn().mockResolvedValue(() => {}),
  })),
}));

import { invoke } from "@tauri-apps/api/core";
import App from "../../App";
import { I18nProvider } from "../../i18n";

type ProjectStateResponse = any;

function makeState(images: { path: string; enabled?: boolean }[] = []): ProjectStateResponse {
  return {
    project_path: null,
    autosave_path: null,
    recovery_available: false,
    dirty: false,
    undo: { can_undo: false, can_redo: false, undo_len: 0, redo_len: 0 },
    editor_preview_mode: "display_referred",
    recent_projects: [],
    recent_files: [],
    session_restore_enabled: true,
    preferences: {
      version: 1,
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
      monitor_color_preview: { mode: "automatic", manual_profile: null, per_monitor_profiles: {} },
    },
    project: {
      version: 1,
      stitch_mode: "panorama",
      images: images.map((img, idx) => ({
        id: idx,
        image: { path: img.path },
        enabled: img.enabled ?? true,
        lens_group_id: "lg0",
        exposure_group_id: null,
        wb_group_id: null,
        wb_kelvin_offset: 0,
        wb_tint_offset: 0,
        viewpoint_correction: false,
        camera_metadata_override: null,
      })),
      lens_groups: [{ id: "lg0", params: { fx: 1, fy: 1 } }],
      lens_profiles: [],
      lens_profile_bindings: {},
      lens_group_camera_overrides: {},
      lens_db_decisions: {},
      response_curves: [],
      lens_group_response_curves: {},
      image_response_curves: {},
      metadata_placement: {
        enabled: true,
        already_positioned_mode: "auto",
        detected_already_positioned: false,
        detection_reason: null,
        images: {},
      },
      photometric: {
        exposure_comp: "on",
        exposure_mode: "scalar",
        seam: "on",
        seam_mode: "simple",
        mask_behavior: "transparent",
        seam_priority_weight: 1,
        seam_smoothness_weight: 1,
        seam_levels: 4,
        blend: "multiband",
        wb_kelvin: 6500,
        wb_tint: 0,
        zero_overlap: false,
        hdr_workflow: "none",
        tonemap: { exposure: 0, contrast: 1, saturation: 1, gamma: 2.2 },
        raw_preprocess: { noise_reduction: false, ca_removal: false },
        vignetting_strength: 1,
      },
      optimize: {
        lens_grouping: "exif",
        focal_bin_mm: 0.5,
        optimize_poses: true,
        fixed_images: [],
        optimize_lens: false,
        optimize_distortion: false,
        optimize_principal_point: false,
        optimize_shift: false,
        optimize_viewpoint: false,
        viewpoint_plane_axis: "z",
        robust_loss: "huber",
        self_calib: "off",
        self_calib_iters: 5,
        optimize_rolling_shutter: false,
        rolling_shutter_default: null,
        vignetting: "off",
        vignetting_terms: 3,
        vignetting_lambda: 0.1,
        ca: "off",
        ca_model: "scale",
      },
      editor: {
        global_yaw_deg: 0,
        global_pitch_deg: 0,
        global_roll_deg: 0,
        view_offset_u: 0,
        view_offset_v: 0,
        projection: "spherical",
        projection_settings: {
          equirectangular_compression: 0,
          cylindrical_compression: 0,
          mercator_compression: 0,
          vedutismo_compression: 0,
        },
        crop_rect: null,
        output_width: 2048,
        output_height: 1024,
        rectilinear_hfov_deg: 90,
      },
      editor_ui: {
        overlays: {
          grid_enabled: true,
          grid_density: 3,
          horizon_enabled: true,
          seam_overlay_enabled: false,
          seam_overlay_mode: "lines",
          mask_overlay_enabled: false,
          exposure_overlay_enabled: false,
          exposure_overlay_mode: "ev",
          ghost_overlay_enabled: false,
          cost_overlay_enabled: false,
          parallax_overlay_enabled: false,
          parallax_overlay_mode: "axis",
        },
        detail_viewer: { mode: "zoom", zoom: 4, source_image_id: null },
        post_process: { preview_mode: "display_referred", hdr_preview_preset: "auto" },
        annotations: { version: 1, layers: [] },
      },
      patches: [],
      control_point_assistant: {
        exclude_from_mask_red: false,
        mask_red_threshold: 128,
        exclusion_rects: {},
        missing_pairs_cap: 50,
        sensitivity_preset: "default",
      },
      straighten_constraints: [],
      parallax: {
        mode: "off",
        planes: [],
        depth_hints: { enabled: false, res_scale: 0.125, conf_min: 0.35, max_images: 6 },
        seam: { parallax_smoothness_weight: 0 },
      },
      output: {
        format: "jpg",
        colorspace: "srgb",
        input_assume: "srgb",
        ldr_profile: "auto",
        hdr_profile: "auto",
      },
      color_management: { enabled: false, ocio_config: null, display: "sRGB", view: "Unmanaged" },
    },
  };
}

const scrollIntoView = vi.fn((_element: Element, _options: ScrollIntoViewOptions) => {});
const originalScrollIntoView = Object.getOwnPropertyDescriptor(Element.prototype, "scrollIntoView");

beforeEach(() => {
  const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
  invokeMock.mockReset();
  eventListeners.clear();
  scrollIntoView.mockClear();
  Object.defineProperty(Element.prototype, "scrollIntoView", {
    configurable: true,
    value(this: Element, options: ScrollIntoViewOptions) {
      scrollIntoView(this, options);
    },
  });
});

afterEach(() => {
  if (originalScrollIntoView) {
    Object.defineProperty(Element.prototype, "scrollIntoView", originalScrollIntoView);
  } else {
    Reflect.deleteProperty(Element.prototype, "scrollIntoView");
  }
});

describe("in-app help", () => {
  it("opens contextual help for the current tab via F1", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_get_monitor_preview_status")
        return Promise.resolve({
          current_monitor: null,
          available_monitors: [],
          mode: "off",
          resolved_source: "",
          resolved_profile_path: null,
          resolved_profile_description: null,
          applied: false,
          warnings: [],
        });
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_get")
        return Promise.resolve(makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]));
      if (cmd === "help_get_page") {
        expect(args?.doc_path).toBe("docs/cookbook/assistant.md");
        return Promise.resolve({
          doc_path: args.doc_path,
          resolved_path: "embedded",
          markdown: "# Setup Workspace\n\n## Control Point Assistant\n",
        });
      }
      if (cmd === "help_get_asset_base64") {
        return Promise.resolve({
          asset_path: args?.asset_path ?? "",
          mime: "image/svg+xml",
          base64: "PHN2Zy8+",
        });
      }
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );
    expect(await screen.findByRole("heading", { name: "Project Assistant" })).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "F1" });

    const drawer = await screen.findByRole("dialog", { name: /Help: / });
    expect(drawer).toBeInTheDocument();
    expect(within(drawer).getByRole("heading", { name: "Setup Workspace" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /^Close Help: / }));
    await waitFor(() => {
      expect(screen.queryByRole("dialog", { name: /Help: / })).toBeNull();
    });
  });

  it("opens the correct doc when switching tabs", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    let lastDocPath: string | null = null;
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_get_monitor_preview_status")
        return Promise.resolve({
          current_monitor: null,
          available_monitors: [],
          mode: "off",
          resolved_source: "",
          resolved_profile_path: null,
          resolved_profile_description: null,
          applied: false,
          warnings: [],
        });
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_get")
        return Promise.resolve(makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]));
      if (cmd === "help_get_page") {
        lastDocPath = args?.doc_path ?? null;
        return Promise.resolve({
          doc_path: args.doc_path,
          resolved_path: "embedded",
          markdown: `# ${args.doc_path}\n`,
        });
      }
      if (cmd === "help_get_asset_base64") {
        return Promise.resolve({
          asset_path: args?.asset_path ?? "",
          mime: "image/svg+xml",
          base64: "PHN2Zy8+",
        });
      }
      // Avoid spurious failures if a tab requests a probe.
      if (cmd === "image_dimensions") return Promise.resolve({ width: 10, height: 10 });
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );
    expect(await screen.findByRole("heading", { name: "Project Assistant" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Open Source Images panel" }));
    expect(await screen.findByRole("heading", { name: "Source Images" })).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "F1" });
    await waitFor(() => {
      expect(lastDocPath).toBe("docs/cookbook/source_images.md");
    });
    expect(await screen.findByRole("dialog", { name: /Help: / })).toBeInTheDocument();
  });

  it("responds to the native Help for this tab menu event", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    let lastDocPath: string | null = null;
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_get_monitor_preview_status")
        return Promise.resolve({
          current_monitor: null,
          available_monitors: [],
          mode: "off",
          resolved_source: "",
          resolved_profile_path: null,
          resolved_profile_description: null,
          applied: false,
          warnings: [],
        });
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_get")
        return Promise.resolve(makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]));
      if (cmd === "help_get_page") {
        lastDocPath = args?.doc_path ?? null;
        return Promise.resolve({
          doc_path: args.doc_path,
          resolved_path: "embedded",
          markdown: `# ${args.doc_path}\n`,
        });
      }
      if (cmd === "help_get_asset_base64")
        return Promise.resolve({
          asset_path: args?.asset_path ?? "",
          mime: "image/svg+xml",
          base64: "PHN2Zy8+",
        });
      if (cmd === "image_dimensions") return Promise.resolve({ width: 10, height: 10 });
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    fireEvent.click(await screen.findByRole("button", { name: "Open Source Images panel" }));
    const listeners = eventListeners.get("menu://help.for_tab") ?? [];
    expect(listeners.length).toBeGreaterThan(0);
    listeners[0]();

    await waitFor(() => {
      expect(lastDocPath).toBe("docs/cookbook/source_images.md");
    });
  });

  it("navigates internal doc links and opens external links from the drawer", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    const requestedDocs: string[] = [];
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_get_monitor_preview_status")
        return Promise.resolve({
          current_monitor: null,
          available_monitors: [],
          mode: "off",
          resolved_source: "",
          resolved_profile_path: null,
          resolved_profile_description: null,
          applied: false,
          warnings: [],
        });
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_get")
        return Promise.resolve(makeState([{ path: "/abs/a.png" }, { path: "/abs/b.png" }]));
      if (cmd === "help_get_page") {
        requestedDocs.push(args?.doc_path ?? "");
        if (args?.doc_path === "docs/cookbook/assistant.md") {
          return Promise.resolve({
            doc_path: args.doc_path,
            resolved_path: "embedded",
            markdown:
              "# Setup Workspace\n\n[Source](./source_images.md#details)\n\n[Site](https://example.com)\n",
          });
        }
        return Promise.resolve({
          doc_path: args.doc_path,
          resolved_path: "embedded",
          markdown: "# Image Setup\n\n## Details\n",
        });
      }
      if (cmd === "help_get_asset_base64")
        return Promise.resolve({
          asset_path: args?.asset_path ?? "",
          mime: "image/svg+xml",
          base64: "PHN2Zy8+",
        });
      if (cmd === "open_external") return Promise.resolve(null);
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    fireEvent.keyDown(window, { key: "F1" });
    const drawer = await screen.findByRole("dialog", { name: /Help: / });

    fireEvent.click(within(drawer).getByRole("link", { name: "Site" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("open_external", { url: "https://example.com" });
    });

    fireEvent.click(within(drawer).getByRole("link", { name: "Source" }));
    const heading = await within(drawer).findByRole("heading", { name: "Details" });
    await waitFor(() => {
      expect(requestedDocs).toContain("docs/cookbook/source_images.md");
      expect(scrollIntoView).toHaveBeenCalledWith(heading, { block: "start" });
    });
  });
});
