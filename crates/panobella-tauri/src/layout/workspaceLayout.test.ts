import { describe, expect, it } from "vite-plus/test";
import {
  clampCpTableHeightPx,
  migrateWorkspaceLayout,
  DEFAULT_WORKSPACE_LAYOUT,
} from "./workspaceLayout";

describe("workspace layout", () => {
  it("clamps the Control Points dock height", () => {
    expect(clampCpTableHeightPx(0)).toBeGreaterThanOrEqual(96);
    expect(clampCpTableHeightPx(10_000)).toBeLessThanOrEqual(480);
    expect(clampCpTableHeightPx(Number.NaN)).toBe(DEFAULT_WORKSPACE_LAYOUT.cp_table.height_px);
  });

  it("migrates the legacy flat format to v2", () => {
    const legacy = {
      sidebar_visible: false,
      sidebar_width_px: 333,
      sections: { jobs: false, preferences: true },
    };
    const layout = migrateWorkspaceLayout(legacy);
    expect(layout.version).toBe(2);
    expect(layout.sidebar.visible).toBe(false);
    expect(layout.sidebar.width_px).toBe(332);
    expect(layout.sidebar.sections.jobs).toBe(false);
    expect(layout.sidebar.sections.preferences).toBe(true);
    // Defaults filled.
    expect(layout.sidebar.sections.workflow).toBe(
      DEFAULT_WORKSPACE_LAYOUT.sidebar.sections.workflow,
    );
    expect(layout.windows.panorama_editor.open).toBe(false);
    expect(layout.cp_table.open).toBe(false);
  });

  it("accepts a v1 shape, keeps its sidebar fields, and fills v2 defaults", () => {
    const input = {
      version: 1,
      sidebar: { visible: true, width_px: 280, sections: { workflow: false } },
    };
    const layout = migrateWorkspaceLayout(input);
    expect(layout.version).toBe(2);
    expect(layout.sidebar.sections.workflow).toBe(false);
    expect(layout.sidebar.sections.jobs).toBe(true);
    expect(layout.windows).toEqual(DEFAULT_WORKSPACE_LAYOUT.windows);
    expect(layout.cp_table).toEqual(DEFAULT_WORKSPACE_LAYOUT.cp_table);
  });

  it("round-trips a v2 layout with window frames", () => {
    const stored = {
      version: 2,
      sidebar: { visible: true, width_px: 260, sections: {} },
      windows: {
        panorama_editor: { open: true, x: 10, y: 20, width: 640, height: 480, z: 7 },
        detail_viewer: { open: false, x: -5, y: 0, width: 1, height: 2, z: 3 },
      },
      cp_table: { open: true, height_px: 260 },
    };
    const layout = migrateWorkspaceLayout(JSON.parse(JSON.stringify(stored)));
    expect(layout.version).toBe(2);
    expect(layout.windows.panorama_editor).toEqual({
      open: true,
      x: 10,
      y: 20,
      width: 640,
      height: 480,
      z: 7,
    });
    // Invalid frames are normalized to safe defaults.
    expect(layout.windows.detail_viewer.open).toBe(false);
    expect(layout.windows.detail_viewer.width).toBeGreaterThanOrEqual(240);
    expect(layout.windows.detail_viewer.height).toBeGreaterThanOrEqual(140);
    expect(layout.cp_table).toEqual({ open: true, height_px: 260 });
  });
});
