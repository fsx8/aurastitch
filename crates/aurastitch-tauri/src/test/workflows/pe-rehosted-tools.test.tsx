import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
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

// jsdom (vitest env) has no PointerEvent, so fireEvent.pointerDown falls back
// to a plain Event whose `button` is undefined — the engine's gesture table
// (which only acts on button 0) then never runs and the color sampler pick
// is untestable through the DOM. Mirror the real browser API (file-local:
// each vitest file gets its own jsdom window); real-Chromium coverage stays
// in the Playwright suite.
declare global {
  interface Window {
    PointerEvent?: unknown;
  }
}
if (typeof window !== "undefined" && !window.PointerEvent) {
  class JsdomPointerEvent extends MouseEvent {
    public pointerId: number;
    public pointerType: string;
    public isPrimary: boolean;
    constructor(type: string, init: PointerEventInit = {}) {
      super(type, init);
      this.pointerId = init.pointerId ?? 0;
      this.pointerType = init.pointerType ?? "";
      this.isPrimary = init.isPrimary ?? false;
    }
  }
  window.PointerEvent = JsdomPointerEvent as unknown as typeof PointerEvent;
}

/**
 * The old Refine-Canvas workflow tests (post-process sidebar, review
 * annotations) rode the older editor chrome that retired with the Exposure
 * interim host. The live features rehosted in the Panorama Editor
 * window keep their IPC contract coverage here:
 * - true-HDR preview toggle → `editor_set_post_process_preview_mode`;
 * - annotation layers add/delete → `project_set_annotations` (via the
 *   PE annotations popover hosting the same EditorAnnotationsPanel);
 * - Post-Process section tonemap edits → `project_set_photometric`
 *   with the patched `tonemap` block.
 * Renderer/interaction coverage stays in PeCanvas.interactions.test.tsx.
 */

// The PE window layout persists in localStorage (windows slice): a leftover
// "open" state would turn the toolbar toggle into a close. Start clean.
beforeEach(() => {
  localStorage.clear();
  // These tests are of the panels: the last start had them.
  localStorage.setItem("aurastitch.pictureWindow", "0");
});

const ONE_BY_ONE_PNG_BASE64 =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO3Z8h8AAAAASUVORK5CYII=";

function makeState(overrides?: {
  annotations?: unknown;
  preview_mode?: "display_referred" | "true_hdr";
}) {
  return {
    project_path: null,
    autosave_path: null,
    recovery_available: false,
    dirty: false,
    undo: { can_undo: false, can_redo: false, undo_len: 0, redo_len: 0 },
    editor_preview_mode: overrides?.preview_mode ?? "display_referred",
    project: {
      version: 1,
      images: [
        { id: 0, image: { path: "/abs/a.png" }, enabled: true, lens_group_id: null },
        { id: 1, image: { path: "/abs/b.png" }, enabled: true, lens_group_id: null },
      ],
      control_points: null,
      photometric: {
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
        tonemap: { exposure: 0, contrast: 0, saturation: 1, gamma: 1 },
      },
      control_point_assistant: {
        exclude_from_mask_red: false,
        mask_red_threshold: 128,
        exclusion_rects: {},
        missing_pairs_cap: 50,
        sensitivity_preset: "default",
      },
      editor_ui: {
        overlays: {
          grid_enabled: false,
          grid_density: 3,
          horizon_enabled: false,
          seam_overlay_enabled: false,
          mask_overlay_enabled: false,
        },
        detail_viewer: { mode: "zoom", zoom: 4, source_image_id: null },
        post_process: { preview_mode: overrides?.preview_mode ?? "display_referred" },
        annotations: overrides?.annotations ?? { version: 1, layers: [] },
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
        output_width: 512,
        output_height: 256,
        rectilinear_hfov_deg: 90,
      },
    },
    recent_projects: [],
    recent_files: [],
    session_restore_enabled: true,
    preferences: {
      classic_window: true,
      version: 1,
      ui_mode: "advanced",
      gpu_default: "if_available",
      gpu_device_id: null,
      cache_dir: null,
      scratch_dir: null,
      cache_max_mb: 1024,
      preview_preset: "balanced",
      thread_count: { mode: "auto" },
      autosave_enabled: false,
      autosave_interval_sec: 30,
      autosave_keep_n: 50,
      project_backup_keep_n: 25,
      monitor_color_preview: { mode: "off", manual_profile: null, per_monitor_profiles: {} },
    },
  };
}

/** Boot-time commands every test answers; specific overrides come first. */
function baseMock(curState: () => unknown) {
  return (cmd: string): Promise<unknown> | null => {
    if (cmd === "project_get") return Promise.resolve(curState());
    if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
    if (cmd === "recipes_list_builtin") return Promise.resolve([]);
    if (cmd === "project_list_recovery_points") return Promise.resolve([]);
    if (cmd === "cache_stats")
      return Promise.resolve({ cache_dir: "/tmp/cache", total_bytes: 0, bytes_by_namespace: {} });
    if (cmd === "jobs_list") return Promise.resolve([]);
    if (cmd === "editor_render_preview")
      return Promise.resolve({
        png_base64: ONE_BY_ONE_PNG_BASE64,
        width: 100,
        height: 50,
        warnings: [],
      });
    if (cmd === "editor_get_render_extras") return Promise.resolve({ gains: null, seam: null });
    if (cmd === "detail_view_render")
      return Promise.resolve({ png_base64: ONE_BY_ONE_PNG_BASE64, width: 64, height: 64 });
    return null;
  };
}

describe("Panorama Editor tools (post-process + annotations IPC contracts)", () => {
  it("toggles the true-HDR preview mode from the PE toolbar", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    let curState: any = makeState();

    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "editor_set_post_process_preview_mode") {
        curState = makeState({ preview_mode: args?.preview_mode ?? "true_hdr" });
        return Promise.resolve(curState);
      }
      const base = baseMock(() => curState)(cmd);
      if (base) return base;
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    fireEvent.click(await screen.findByRole("button", { name: "Panorama Editor" }));
    const peWindow = await screen.findByTestId("panorama-editor-window");

    // The eye-style HDR toggle lives in the PE toolbar ("Preview mode").
    fireEvent.click(await within(peWindow).findByRole("button", { name: "Preview mode" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("editor_set_post_process_preview_mode", {
        preview_mode: "true_hdr",
      });
    });
  });

  it("adds and deletes an annotation layer from the PE annotations popover", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    let curState: any = makeState({ annotations: { version: 1, layers: [] } });

    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "project_set_annotations") {
        curState = makeState({ annotations: args.annotations });
        return Promise.resolve(curState);
      }
      const base = baseMock(() => curState)(cmd);
      if (base) return base;
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    // Stable id for the delete assertion.
    const cryptoObj: any = (globalThis as any).crypto;
    if (cryptoObj?.randomUUID) {
      vi.spyOn(cryptoObj, "randomUUID").mockReturnValue("uuid1");
    }

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    fireEvent.click(await screen.findByRole("button", { name: "Panorama Editor" }));
    const peWindow = await screen.findByTestId("panorama-editor-window");

    // Open the AuraStitch annotations popover (quieter tool group).
    fireEvent.click(within(peWindow).getByRole("button", { name: "Annotations" }));
    const popover = await within(peWindow).findByTestId("pe-annotations-popover");

    // Add a layer → the annotations document is persisted. The document
    // seeds one default layer, so the add makes two.
    fireEvent.click(within(popover).getByRole("button", { name: "ann-add-layer" }));
    await waitFor(() => {
      const lastCall = (invokeMock as any).mock.calls
        .filter((c: any[]) => c[0] === "project_set_annotations")
        .at(-1);
      const layers = lastCall?.[1]?.annotations?.layers ?? [];
      expect(layers.length).toBe(2);
    });

    // Delete it → the document's layer list empties. The layer id is
    // generated, so address the delete button by its role within the layer
    // row (aria-label ann-layer-delete-<id>).
    const deleteButtons = within(popover).getAllByRole("button", {
      name: /^ann-layer-delete-/,
    });
    fireEvent.click(deleteButtons[deleteButtons.length - 1]);
    await waitFor(() => {
      const lastCall = (invokeMock as any).mock.calls
        .filter((c: any[]) => c[0] === "project_set_annotations")
        .at(-1);
      const layers = lastCall?.[1]?.annotations?.layers ?? [];
      expect(layers.length).toBe(1);
    });
  });

  it("maps the PE Post-Process section onto the photometric tonemap IPC", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    let curState: any = makeState();

    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "project_set_photometric") {
        curState = {
          ...curState,
          dirty: true,
          project: {
            ...curState.project,
            photometric: args?.settings ?? curState.project.photometric,
          },
        };
        return Promise.resolve(curState);
      }
      const base = baseMock(() => curState)(cmd);
      if (base) return base;
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    fireEvent.click(await screen.findByRole("button", { name: "Panorama Editor" }));
    const peWindow = await screen.findByTestId("panorama-editor-window");

    // Open the Post Process section and push the exposure slider.
    fireEvent.click(within(peWindow).getByTestId("pe-section-post_process"));
    const exposureSlider = await within(peWindow).findByLabelText("Post-process exposure");
    fireEvent.change(exposureSlider, { target: { value: "1.5" } });

    await waitFor(() => {
      const lastCall = (invokeMock as any).mock.calls
        .filter((c: any[]) => c[0] === "project_set_photometric")
        .at(-1);
      const tonemap = lastCall?.[1]?.settings?.tonemap;
      expect(tonemap).toEqual(
        expect.objectContaining({ exposure: 1.5, contrast: 0, saturation: 1, gamma: 1 }),
      );
    });

    // The Reset icon row restores the tonemap defaults through the same IPC.
    fireEvent.click(within(peWindow).getByTitle("Reset post-process to defaults"));
    await waitFor(() => {
      const lastCall = (invokeMock as any).mock.calls
        .filter((c: any[]) => c[0] === "project_set_photometric")
        .at(-1);
      expect(lastCall?.[1]?.settings?.tonemap).toEqual({
        exposure: 0,
        contrast: 0,
        saturation: 1,
        gamma: 1,
      });
    });
  });

  it("color sampler: toolbar toggle + canvas click → sample_pixel_color readout, ESC exits", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    const curState: any = makeState();

    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "sample_pixel_color") {
        return Promise.resolve({
          rgb8: [255, 128, 0],
          rgb_f32: [1, 0.50196, 0],
          u: args?.u ?? 0.5,
          v: args?.v ?? 0.5,
          x_base: 256,
          y_base: 128,
          preview_mode: "display_referred",
        });
      }
      const base = baseMock(() => curState)(cmd);
      if (base) return base;
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    fireEvent.click(await screen.findByRole("button", { name: "Panorama Editor" }));
    const peWindow = await screen.findByTestId("panorama-editor-window");

    // The sampler is a modal toolbar tool: toggle it on.
    const samplerButton = await within(peWindow).findByRole("button", { name: "Color sampler" });
    fireEvent.click(samplerButton);
    expect(samplerButton.getAttribute("aria-pressed")).toBe("true");

    // A click on the canvas reports the sampled values; the readout shows the
    // 8-bit triple, the float values, and the preview-mode label.
    const canvas = await within(peWindow).findByTestId("pe-canvas");
    fireEvent.pointerDown(canvas, { button: 0, pointerId: 1, shift: false });
    const readout = await within(peWindow).findByTestId("pe-sampler-readout");
    await waitFor(() => {
      expect(within(readout).getByTestId("pe-sampler-rgb8").textContent).toBe("255, 128, 0");
    });
    expect(within(readout).getByTestId("pe-sampler-float").textContent).toContain(
      "float: 1.0000, 0.5020, 0.0000",
    );
    expect(within(readout).getByTestId("pe-sampler-mode").textContent).toContain(
      "display-referred preview",
    );
    const sampleCall = (invokeMock as any).mock.calls.find(
      (c: any[]) => c[0] === "sample_pixel_color",
    );
    expect(sampleCall?.[1]?.u).toBeCloseTo(0.5, 2);
    expect(sampleCall?.[1]?.v).toBeCloseTo(0.5, 2);

    // ESC leaves the sampler tool (back to pan).
    fireEvent.keyDown(window, { key: "Escape" });
    expect(samplerButton.getAttribute("aria-pressed")).toBe("false");
  });

  it("detail viewer: Save snapshot… renders the patch and writes the picked PNG", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    const curState: any = makeState();

    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "dialog_save_file") return Promise.resolve("/tmp/dv-snap.png");
      if (cmd === "detail_view_save_snapshot") {
        return Promise.resolve({ width: 512, height: 512, path: "/tmp/dv-snap.png" });
      }
      const base = baseMock(() => curState)(cmd);
      if (base) return base;
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    // The window layout persists in localStorage: seed the Detail Viewer as
    // open (the toolbar only hosts the PE toggle).
    localStorage.setItem(
      "aurastitch.workspace_layout",
      JSON.stringify({
        version: 2,
        windows: {
          panorama_editor: { open: false, x: 48, y: 56, width: 560, height: 380, z: 1 },
          detail_viewer: { open: true, x: 640, y: 120, width: 360, height: 320, z: 2 },
        },
      }),
    );

    render(
      <I18nProvider>
        <App />
      </I18nProvider>,
    );

    const dvWindow = await screen.findByTestId("detail-viewer-window");

    fireEvent.click(await within(dvWindow).findByRole("button", { name: "Save snapshot…" }));

    await waitFor(() => {
      const call = (invokeMock as any).mock.calls.find(
        (c: any[]) => c[0] === "detail_view_save_snapshot",
      );
      expect(call).toBeTruthy();
      // The visible patch's native-resolution render, written to the
      // dialog-provided (typed save-path) location.
      expect(call?.[1]).toEqual({
        u: 0.5,
        v: 0.5,
        patch_w: 512,
        patch_h: 512,
        mode: "zoom",
        zoom: 4,
        preferred_source_id: null,
        stitched: true,
        out_path: "/tmp/dv-snap.png",
      });
    });
  });
});
