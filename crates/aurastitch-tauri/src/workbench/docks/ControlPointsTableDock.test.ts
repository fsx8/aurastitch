import { describe, expect, it } from "vite-plus/test";
import {
  DEFAULT_CP_EDITOR_PREFERENCES,
  getCpEditorPreferences,
  setCpEditorPreferences,
} from "../../app/cpEditorPreferences";
import { cpColorIndex, cpPairNumbering } from "../cpColors";
import { MENU_TREE } from "../shell/menuTree";
import { buildDockRows, sortDockRows, type DockRow } from "./ControlPointsTableDock";

/** Dock row model + the shared numbering/colors. */
describe("Control Points table dock model", () => {
  const points = [
    // Pair (4,6): three points — Num restarts per pair.
    {
      index: 0,
      image_i: 4,
      image_j: 6,
      point_i: [0, 0] as [number, number],
      point_j: [1, 1] as [number, number],
      enabled: true,
      weight: 3,
      kind: "normal",
      error_px: 1.9,
    },
    {
      index: 1,
      image_i: 4,
      image_j: 6,
      point_i: [0, 0] as [number, number],
      point_j: [1, 1] as [number, number],
      enabled: true,
      weight: 3,
      kind: "normal",
      error_px: 2.9,
    },
    // Pair (2,3): reuses the same per-pair numbers.
    {
      index: 2,
      image_i: 2,
      image_j: 3,
      point_i: [0, 0] as [number, number],
      point_j: [1, 1] as [number, number],
      enabled: true,
      weight: 3,
      kind: "normal",
      error_px: 2.1,
    },
  ];

  it("numbers points per pair and carries the response data", () => {
    const rows = buildDockRows(points);
    expect(rows.map((row) => row.num)).toEqual([1, 2, 1]);
    expect(rows.map((row) => row.error_px)).toEqual([1.9, 2.9, 2.1]);
    expect(rows.every((row) => row.kind === "normal")).toBe(true);
  });

  it("sorts distance descending by default", () => {
    const rows = sortDockRows(buildDockRows(points), "distance", true);
    expect(rows.map((row) => row.error_px)).toEqual([2.9, 2.1, 1.9]);
    const ascending = sortDockRows(buildDockRows(points), "distance", false);
    expect(ascending.map((row) => row.error_px)).toEqual([1.9, 2.1, 2.9]);
  });

  it("sorts by num and image columns", () => {
    const byNum = sortDockRows(buildDockRows(points), "num", false);
    expect(byNum.map((row) => row.num)).toEqual([1, 1, 2]);
    const byImage = sortDockRows(buildDockRows(points), "image_i", true);
    expect(byImage[0]).toMatchObject({ image_i: 4 });
  });

  it("assigns stable identity colors from pair + number", () => {
    expect(cpColorIndex(4, 6, 1)).toBe(cpColorIndex(4, 6, 1));
    const nums = cpPairNumbering(points);
    expect(nums).toEqual([1, 2, 1]);
  });
});

/** CP editor preference store defaults. */
describe("cp editor preferences", () => {
  it("defaults to auto jump/link/add/contrast on and the 31px 3x loupe", () => {
    expect(DEFAULT_CP_EDITOR_PREFERENCES.auto_jump).toBe(true);
    expect(DEFAULT_CP_EDITOR_PREFERENCES.link_scrollbars).toBe(true);
    expect(DEFAULT_CP_EDITOR_PREFERENCES.auto_add).toBe(true);
    expect(DEFAULT_CP_EDITOR_PREFERENCES.auto_contrast).toBe(true);
    expect(DEFAULT_CP_EDITOR_PREFERENCES.loupe_size_px).toBe(31);
    expect(DEFAULT_CP_EDITOR_PREFERENCES.loupe_magnification).toBe(3);
  });

  it("toggles and re-reads the stored value", () => {
    const before = getCpEditorPreferences().auto_add;
    setCpEditorPreferences({ auto_add: !before });
    expect(getCpEditorPreferences().auto_add).toBe(!before);
    setCpEditorPreferences({ auto_add: before });
    expect(getCpEditorPreferences().auto_add).toBe(before);
  });
});

/** The Control Points menu ships enabled entries. */
describe("menu tree E5 entries", () => {
  const findMenu = (id: string) => MENU_TREE.find((menu) => menu.id === id);

  it("has a Control Points menu with prefs, generate and delete entries", () => {
    const menu = findMenu("control_points");
    expect(menu).toBeTruthy();
    const ids = menuItems(menu!.items).map((item) => item.id);
    expect(ids).toEqual(
      expect.arrayContaining([
        "cp.editor.auto_jump",
        "cp.editor.link_scrollbars",
        "cp.editor.auto_add",
        "cp.editor.auto_contrast",
        "cp.generate_selected",
        "cp.generate_all",
        "cp.delete_all",
        "cp.delete_worst",
      ]),
    );
    for (const item of menuItems(menu!.items)) {
      expect(item.disabled, `${item.id} must not be carried disabled`).toBeFalsy();
    }
  });

  it("ships Project ▸ Optimize / Initialize and Optimize enabled", () => {
    const menu = findMenu("project");
    const ids = menuItems(menu!.items).map((item) => item.id);
    expect(ids).toContain("project.optimize");
    expect(ids).toContain("project.initialize_and_optimize");
    for (const item of menuItems(menu!.items)) {
      if (item.id === "project.optimize" || item.id === "project.initialize_and_optimize") {
        expect(item.disabledEpic, `${item.id} must not carry an epic placeholder`).toBeUndefined();
      }
    }
  });

  it("routes Tools ▸ Control Point Assistant live", () => {
    const tools = findMenu("tools");
    const assistant = menuItems(tools!.items).find(
      (item) => item.id === "tools.control_point_assistant",
    );
    expect(assistant).toBeTruthy();
    expect(assistant!.disabled).toBeFalsy();
  });
});

function menuItems(
  items: Array<unknown>,
): Array<{ id: string; disabled?: boolean; disabledEpic?: string }> {
  const out: Array<{ id: string; disabled?: boolean; disabledEpic?: string }> = [];
  for (const entry of items) {
    if (entry === "separator") continue;
    const item = entry as {
      id: string;
      disabled?: boolean;
      disabledEpic?: string;
      items?: unknown[];
    };
    out.push(item);
    if (item.items) out.push(...menuItems(item.items));
  }
  return out;
}

// Keep the DockRow type import used even if the assertions above change.
export type { DockRow };
