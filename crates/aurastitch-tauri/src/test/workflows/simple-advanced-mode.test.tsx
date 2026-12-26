import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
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
import { openAuraStitchExtras } from "./openAuraStitchExtras";

const ONE_BY_ONE_PNG_BASE64 =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO3Z8h8AAAAASUVORK5CYII=";

function makeState(overrides: any = {}) {
  const baseProject = {
    version: 1,
    stitch_mode: "panorama",
    images: [
      {
        id: 0,
        image: { path: "/abs/a.png" },
        enabled: true,
        lens_group_id: "lg0",
        exposure_group_id: null,
        wb_group_id: null,
        wb_kelvin_offset: 0,
        wb_tint_offset: 0,
        viewpoint_correction: false,
        camera_metadata_override: null,
      },
      {
        id: 1,
        image: { path: "/abs/b.png" },
        enabled: true,
        lens_group_id: "lg0",
        exposure_group_id: null,
        wb_group_id: null,
        wb_kelvin_offset: 0,
        wb_tint_offset: 0,
        viewpoint_correction: false,
        camera_metadata_override: null,
      },
    ],
    lens_groups: [{ id: "lg0", params: { fx: 1, fy: 1 } }],
    lens_profiles: [],
    lens_profile_bindings: {},
    lens_group_camera_overrides: {},
    lens_db_decisions: {},
    response_curves: [],
    lens_group_response_curves: {},
    image_response_curves: {},
    control_points: {
      version: 1,
      points: [
        {
          image_i: 0,
          image_j: 1,
          point_i: [64, 64],
          point_j: [96, 64],
          enabled: true,
        },
      ],
    },
    rig: null,
    stereo: null,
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
    output: {
      format: "jpg",
      colorspace: "srgb",
      input_assume: "srgb",
      ldr_profile: "auto",
      hdr_profile: "auto",
    },
    color_management: {
      enabled: false,
      ocio_config: null,
      display: "sRGB",
      view: "Unmanaged",
    },
    parallax: {
      mode: "off",
      planes: [],
      depth_hints: { enabled: false, res_scale: 0.125, conf_min: 0.35, max_images: 6 },
      seam: { parallax_smoothness_weight: 0 },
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
      detail_viewer: {
        mode: "zoom",
        zoom: 4,
        source_image_id: null,
      },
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
  };

  const basePreferences = {
    version: 1,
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
    monitor_color_preview: {
      mode: "automatic",
      manual_profile: null,
      per_monitor_profiles: {},
    },
  };

  return {
    project_path: null,
    autosave_path: null,
    recovery_available: false,
    dirty: false,
    undo: { can_undo: true, can_redo: true, undo_len: 1, redo_len: 1 },
    editor_preview_mode: "display_referred",
    recent_projects: [],
    recent_files: [],
    session_restore_enabled: true,
    ...overrides,
    project: {
      ...baseProject,
      ...(overrides.project ?? {}),
      photometric: { ...baseProject.photometric, ...(overrides.project?.photometric ?? {}) },
      optimize: { ...baseProject.optimize, ...(overrides.project?.optimize ?? {}) },
      output: { ...baseProject.output, ...(overrides.project?.output ?? {}) },
      color_management: {
        ...baseProject.color_management,
        ...(overrides.project?.color_management ?? {}),
      },
      parallax: { ...baseProject.parallax, ...(overrides.project?.parallax ?? {}) },
      metadata_placement: {
        ...baseProject.metadata_placement,
        ...(overrides.project?.metadata_placement ?? {}),
      },
      editor: { ...baseProject.editor, ...(overrides.project?.editor ?? {}) },
      editor_ui: {
        ...baseProject.editor_ui,
        ...(overrides.project?.editor_ui ?? {}),
        overlays: {
          ...baseProject.editor_ui.overlays,
          ...(overrides.project?.editor_ui?.overlays ?? {}),
        },
        detail_viewer: {
          ...baseProject.editor_ui.detail_viewer,
          ...(overrides.project?.editor_ui?.detail_viewer ?? {}),
        },
      },
      control_point_assistant: {
        ...baseProject.control_point_assistant,
        ...(overrides.project?.control_point_assistant ?? {}),
      },
    },
    preferences: {
      ...basePreferences,
      ...(overrides.preferences ?? {}),
      monitor_color_preview: {
        ...basePreferences.monitor_color_preview,
        ...(overrides.preferences?.monitor_color_preview ?? {}),
      },
    },
  };
}

beforeEach(() => {
  localStorage.clear();
  const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
  invokeMock.mockReset();
});

describe("simple vs advanced mode parity", () => {
  it("defaults to simple mode for new preferences", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    let currentState = makeState();
    delete currentState.preferences;

    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "project_get") return Promise.resolve(currentState);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "settings_set_preferences") {
        currentState = makeState({ ...currentState, preferences: args.preferences });
        return Promise.resolve({ preferences: currentState.preferences });
      }
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    expect(await screen.findByLabelText("Switch to Simple mode")).toBeChecked();
    expect(screen.queryByRole("button", { name: "Masks" })).not.toBeInTheDocument();
  });

  it("persists ui mode and toggles advanced workflow tabs", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    let currentState = makeState({ preferences: { ui_mode: "simple" } });

    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "project_get") return Promise.resolve(currentState);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "settings_set_preferences") {
        currentState = makeState({ ...currentState, preferences: args.preferences });
        return Promise.resolve({ preferences: currentState.preferences });
      }
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    expect(await screen.findByLabelText("Switch to Simple mode")).toBeChecked();
    expect(screen.queryByRole("button", { name: "Masks" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Color & Seams" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByLabelText("Switch to Advanced mode"));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith(
        "settings_set_preferences",
        expect.objectContaining({ preferences: expect.objectContaining({ ui_mode: "advanced" }) }),
      );
    });

    expect(await screen.findByLabelText("Switch to Advanced mode")).toBeChecked();

    // The inspector tool chips retired with their surfaces — the
    // Panorama Editor window hosts the tools now; the Exposure panel shows
    // the photometric tools + editor canvas in advanced mode.
    fireEvent.click(screen.getByRole("button", { name: "Open Exposure panel" }));
    await openAuraStitchExtras();
    expect(await screen.findByLabelText("Temperature (Kelvin)")).toBeInTheDocument();

    // Switching back to Simple raises the mode-switch warning (the
    // no-reset deviation copy); OK switches the mode without
    // touching the project, and the advanced panels leave the sidebar.
    fireEvent.click(screen.getByLabelText("Switch to Simple mode"));
    expect(await screen.findByRole("alertdialog")).toHaveTextContent(
      /never resets or loses project data/,
    );
    fireEvent.click(screen.getByRole("button", { name: "OK" }));
    expect(await screen.findByLabelText("Switch to Simple mode")).toBeChecked();
    expect(screen.queryByRole("button", { name: "Open Exposure panel" })).not.toBeInTheDocument();
    await waitFor(() => {
      expect(screen.queryByLabelText("Temperature (Kelvin)")).not.toBeInTheDocument();
    });
    expect(invokeMock).toHaveBeenCalledWith(
      "settings_set_preferences",
      expect.objectContaining({ preferences: expect.objectContaining({ ui_mode: "simple" }) }),
    );
  });

  it("hides advanced source image controls in simple mode without mutating project state", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    let currentState = makeState({
      preferences: { ui_mode: "simple" },
      project: {
        images: [
          {
            id: 0,
            image: { path: "/abs/a.png" },
            enabled: true,
            lens_group_id: "lg0",
            exposure_group_id: "exp-1",
            wb_group_id: "wb-1",
            wb_kelvin_offset: 250,
            wb_tint_offset: 0.15,
            viewpoint_correction: true,
            camera_metadata_override: { camera_make: "Aura" },
          },
          {
            id: 1,
            image: { path: "/abs/b.png" },
            enabled: true,
            lens_group_id: "lg0",
            exposure_group_id: null,
            wb_group_id: null,
            wb_kelvin_offset: 0,
            wb_tint_offset: 0,
            viewpoint_correction: false,
            camera_metadata_override: null,
          },
        ],
        rig: {
          version: 1,
          name: "stereo",
          slots: [
            {
              id: "left",
              label: "Left",
              rotation_rig_from_cam: [
                [1, 0, 0],
                [0, 1, 0],
                [0, 0, 1],
              ],
              translation_rig: null,
              lock_rotation: true,
              lock_translation: true,
            },
          ],
          instances: [{ id: "capture0", slots: { left: 0 } }],
        },
        stereo: {
          enabled: true,
          baseline_m: 0.064,
          left_slot_id: "left",
          right_slot_id: "left",
          convergence: { mode: "parallel" },
          lock_seams_across_eyes: true,
        },
        metadata_placement: {
          enabled: false,
          already_positioned_mode: "off",
          detected_already_positioned: false,
          detection_reason: null,
          images: { "0": { enabled: false } },
        },
      },
    });
    const projectJsonBefore = JSON.stringify(currentState.project);

    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "project_get") return Promise.resolve(currentState);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "image_dimensions") return Promise.resolve({ width: 8000, height: 4000 });
      if (cmd === "settings_set_preferences") {
        currentState = makeState({
          ...currentState,
          preferences: args.preferences,
          project: currentState.project,
        });
        return Promise.resolve({ preferences: currentState.preferences });
      }
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Open Source Images panel" }));
    await screen.findByTestId("source-images-panel");

    // Simple mode hides the advanced AuraStitch extras behind the
    // indicator; the table itself stays.
    expect(
      await screen.findByText(/Hidden advanced alignment settings are active/i),
    ).toBeInTheDocument();
    expect(screen.queryByText("AuraStitch extras")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Link Exposure" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByLabelText("Switch to Advanced mode"));

    // Advanced bulk tools live in the Source Images extras.
    await openAuraStitchExtras();
    // The extras menus are real disclosure buttons now —
    // the items mount when the menu is opened.
    fireEvent.click(screen.getByRole("button", { name: "Adjust selected" }));
    expect(screen.getByRole("button", { name: "Link Exposure" })).toBeInTheDocument();
    // Rig/stereo live in the Project Settings panel's extras.
    fireEvent.click(await screen.findByRole("button", { name: "Open Project Settings panel" }));
    await openAuraStitchExtras();
    expect((await screen.findAllByText("Stereo workflow")).length).toBeGreaterThan(0);
    expect(JSON.stringify(currentState.project)).toBe(projectJsonBefore);
  });

  it("keeps shortcuts functional after mode switches and gates the advanced photometric extras", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    let currentState = makeState({
      preferences: { ui_mode: "simple" },
      project: {
        output: { ldr_profile: "display_p3", hdr_profile: "linear_rec2020" },
        color_management: {
          enabled: true,
          ocio_config: "/cfg.ocio",
          display: "sRGB",
          view: "ACES 1.0 SDR-video",
        },
      },
    });

    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "project_get") return Promise.resolve(currentState);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "recipes_list_builtin") return Promise.resolve([]);
      if (cmd === "project_list_recovery_points") return Promise.resolve([]);
      if (cmd === "cache_stats")
        return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "settings_set_preferences") {
        currentState = makeState({
          ...currentState,
          preferences: args.preferences,
          project: currentState.project,
        });
        return Promise.resolve({ preferences: currentState.preferences });
      }
      if (cmd === "project_undo") return Promise.resolve(currentState);
      if (cmd === "project_redo") return Promise.resolve(currentState);
      return Promise.reject(new Error(`unexpected command ${cmd} args=${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    // Simple mode: advanced editor state (color management, custom output
    // profiles) stays ACTIVE, but the advanced panels are hidden from the
    // sidebar and their navigation commands are disabled — the panel cannot
    // be reached, so its advanced controls cannot be touched either.
    expect(screen.queryByRole("button", { name: "Open Exposure panel" })).not.toBeInTheDocument();
    fireEvent.keyDown(window, { key: "5", ctrlKey: true });
    await screen.findByRole("heading", { level: 1, name: "Project Assistant" });
    expect(screen.queryByLabelText("Temperature (Kelvin)")).not.toBeInTheDocument();

    fireEvent.click(screen.getByLabelText("Switch to Advanced mode"));
    // The Exposure panel is reachable again in Advanced mode; the advanced
    // editor state (color management, custom profiles) survived Simple mode.
    fireEvent.click(await screen.findByRole("button", { name: "Open Exposure panel" }));
    await openAuraStitchExtras();
    expect(await screen.findByLabelText("Temperature (Kelvin)")).toBeInTheDocument();

    // Mod+5 (Go: Exposure) still routes after the mode switch.
    fireEvent.keyDown(window, { key: "5", ctrlKey: true });
    expect(
      await screen.findByRole("button", { name: "Apply Photometric Settings" }),
    ).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "z", ctrlKey: true });
    fireEvent.keyDown(window, { key: "Z", ctrlKey: true, shiftKey: true });

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("project_undo");
      expect(invokeMock).toHaveBeenCalledWith("project_redo");
    });
  });
});
