import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

let ipcHandler: ((command: string, args?: unknown) => unknown) | null = null;

vi.mock("@tauri-apps/api/mocks", () => ({
  mockConvertFileSrc: vi.fn(),
  mockIPC: vi.fn((handler) => {
    ipcHandler = handler;
  }),
  mockWindows: vi.fn(),
}));

import { installBrowserMockRuntime } from "./runtime";

/** First decoded bytes of a base64 PNG payload (the 8-byte signature start). */
function pngMagic(base64: string): number[] {
  const bytes = atob(base64);
  return Array.from(bytes.slice(0, 4), (ch) => ch.charCodeAt(0));
}

const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47];

function dialogs() {
  return window.__AURASTITCH_MOCK_DIALOGS__!;
}

describe("browser mock runtime", () => {
  beforeEach(() => {
    ipcHandler = null;
    localStorage.clear();
    delete window.__AURASTITCH_MOCK_DIALOGS__;
  });

  it("returns the saved preferences envelope when the UI mode changes", () => {
    installBrowserMockRuntime(new URLSearchParams("tab=editor"));

    const result = ipcHandler?.("settings_set_preferences", {
      preferences: { version: 1, ui_mode: "simple" },
    }) as { preferences?: { ui_mode?: string } } | null;

    expect(result?.preferences?.ui_mode).toBe("simple");
    expect(ipcHandler?.("settings_get")).toMatchObject({
      preferences: { ui_mode: "simple" },
    });
  });

  it("resizes the visible crop while retaining the base sizing contract", () => {
    installBrowserMockRuntime(new URLSearchParams("tab=preview"));
    ipcHandler?.("editor_set_output_size", { width: 10098, height: 5049 });
    ipcHandler?.("editor_set_crop_rect", { x: 2000, y: 0, width: 5714, height: 5049 });
    const result = ipcHandler?.("editor_set_output_size", {
      width: 2343,
      height: 2070,
      cropped: true,
    }) as {
      project: {
        editor: {
          output_width: number;
          output_height: number;
          crop_rect: { width: number; height: number };
        };
      };
    };
    expect(result.project.editor).toMatchObject({
      output_width: 4141,
      output_height: 2070,
      crop_rect: { width: 2343, height: 2070 },
    });
    const legacy = ipcHandler?.("editor_set_output_size", {
      width: 1000,
      height: 1000,
    }) as typeof result;
    expect(legacy.project.editor.output_width).toBe(1000);
    expect(legacy.project.editor.crop_rect.width).toBeLessThan(1000);
  });
});

describe("browser mock dialog fakes", () => {
  beforeEach(() => {
    ipcHandler = null;
    localStorage.clear();
    delete window.__AURASTITCH_MOCK_DIALOGS__;
  });

  function install() {
    installBrowserMockRuntime(new URLSearchParams("tab=mask"));
    return dialogs();
  }

  it("serves a scripted open result once, then the canned default", () => {
    const fake = install();
    fake.setNextOpen(["/tmp/picked-mask.png"]);

    expect(ipcHandler?.("dialog_open_files", { title: "Load mask PNG" })).toEqual([
      "/tmp/picked-mask.png",
    ]);
    // One-shot: the next open falls back to the canned synthetic file.
    expect(ipcHandler?.("dialog_open_files", {})).toEqual(["/profile/out/pano-final.png"]);
    expect(fake.calls.map((call) => call.command)).toEqual([
      "dialog_open_files",
      "dialog_open_files",
    ]);
    expect(fake.calls[0].args).toMatchObject({ title: "Load mask PNG" });
  });

  it("serves a scripted save result once and honors a scripted cancel", () => {
    const fake = install();
    fake.setNextSave("/tmp/saved-mask.png");
    expect(ipcHandler?.("dialog_save_file", { title: "Save mask PNG" })).toBe(
      "/tmp/saved-mask.png",
    );
    // Without a preset the deterministic generated path comes back.
    const generated = ipcHandler?.("dialog_save_file", {
      default_path: "/tmp/mask_0.png",
      filters: [{ name: "PNG", extensions: ["png"] }],
    }) as string;
    expect(generated).toMatch(/^\/tmp\/saved-\d+\.png$/);

    fake.setNextSave(null);
    expect(ipcHandler?.("dialog_save_file", {})).toBeNull();
    expect(fake.calls).toHaveLength(3);
  });

  it("captures a mask save with a valid PNG and round-trips it through load", () => {
    const fake = install();
    const baselineOverlay = (
      ipcHandler!("mask_get_overlay", { image_id: 0, opacity: 0.6 }) as { png_base64: string }
    ).png_base64;

    // Paint one red dab through the panel's stroke-commit command, then save
    // it (the panel picks the path through the scripted dialog).
    ipcHandler?.("mask_draw_brush_stroke", {
      image_id: 0,
      dabs: [{ x: 4096, y: 2048 }],
      radius: 40,
      channel: 0,
      value: 255,
      hardness: 1,
    });
    fake.setNextSave("/tmp/e2e-mask.png");
    expect(ipcHandler?.("dialog_save_file", { title: "Save mask PNG" })).toBe("/tmp/e2e-mask.png");
    expect(
      ipcHandler?.("mask_save_png", { image_id: 0, out_path: "/tmp/e2e-mask.png" }),
    ).toMatchObject({ path: "/tmp/e2e-mask.png" });

    expect(fake.savedMasks).toHaveLength(1);
    expect(fake.savedMasks[0]).toMatchObject({ image_id: 0, out_path: "/tmp/e2e-mask.png" });
    // The captured content is a real PNG (canvas-less environments fall back
    // to the static synthetic PNG, still a valid signature).
    expect(pngMagic(fake.savedMasks[0].png_base64)).toEqual(PNG_SIGNATURE);
    // The mock mirrored the backend's sidecar write into the fake file store.
    expect(ipcHandler?.("mask_get_overlay", { image_id: 0, opacity: 0.6 })).toMatchObject({
      png_base64: fake.savedMasks[0].png_base64,
    });

    // Clear, then load the saved file back: the overlay serves the loaded
    // content verbatim (the e2e asserts its painted pixels in a real browser).
    ipcHandler?.("mask_clear", { image_id: 0 });
    expect(ipcHandler?.("mask_get_overlay", { image_id: 0, opacity: 0.6 })).toMatchObject({
      png_base64: baselineOverlay,
    });
    fake.setNextOpen(["/tmp/e2e-mask.png"]);
    expect(ipcHandler?.("dialog_open_files", { title: "Load mask PNG" })).toEqual([
      "/tmp/e2e-mask.png",
    ]);
    expect(ipcHandler?.("mask_load_png", { image_id: 0, path: "/tmp/e2e-mask.png" })).toMatchObject(
      { dirty: true },
    );
    expect(fake.loadedMasks).toEqual([{ image_id: 0, path: "/tmp/e2e-mask.png" }]);
    expect(ipcHandler?.("mask_get_overlay", { image_id: 0, opacity: 0.6 })).toMatchObject({
      png_base64: fake.savedMasks[0].png_base64,
    });
  });

  it("loads scripted file-store content for an unpainted path", () => {
    const fake = install();
    const preset =
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    fake.setFile("/tmp/preset.png", preset);
    fake.setNextOpen(["/tmp/preset.png"]);
    expect(ipcHandler?.("dialog_open_files", {})).toEqual(["/tmp/preset.png"]);
    ipcHandler?.("mask_load_png", { image_id: 2, path: "/tmp/preset.png" });
    expect(ipcHandler?.("mask_get_overlay", { image_id: 2, opacity: 0.6 })).toEqual({
      png_base64: preset,
    });
  });

  it("reset clears presets, captures and the file store", () => {
    const fake = install();
    fake.setNextSave("/tmp/x.png");
    fake.setFile("/tmp/x.png", "iVBORw0KGgo=");
    ipcHandler?.("dialog_save_file", {});
    expect(fake.calls).toHaveLength(1);
    fake.reset();
    expect(fake.calls).toHaveLength(0);
    expect(fake.savedMasks).toHaveLength(0);
    // A cleared preset falls back to the canned default again.
    expect(ipcHandler?.("dialog_open_files", {})).toEqual(["/profile/out/pano-final.png"]);
  });
});
