import { describe, expect, it } from "vite-plus/test";
import { makeState } from "../../../test/appTestHarness";
import { COLUMNS, editCommands, newGroupName, sortRows, type TableRow } from "./photoTable";

const column = (id: string) => COLUMNS.find((entry) => entry.id === id)!;
const rows: TableRow[] = makeState([
  { path: "/c/b10.jpg" },
  { path: "/c/b2.jpg" },
  { path: "/c/a.jpg" },
]).project.images.map((photo: TableRow["photo"], index: number) => ({
  photo: { ...photo, exposure_gain_rgb: index === 1 ? [2, 2, 2] : null },
  number: index + 1,
  angles: index === 2 ? null : [30 - index * 60, 0, 0],
  size: "",
}));
const order = (id: string, down = false) =>
  sortRows(rows, { column: id, down }, "en").map((row) => row.number);

describe("table of all photos", () => {
  it("sorts names as people do and keeps empty values at the end", () => {
    expect(order("name")).toEqual([3, 2, 1]);
    expect(order("yaw")).toEqual([2, 1, 3]);
    expect(order("yaw", true)).toEqual([1, 2, 3]);
    expect(sortRows(rows, null, "en")).toBe(rows);
  });

  it("turns a typed angle into a pose of that photo", () => {
    expect(editCommands(column("yaw"), rows[0], "-44,5\u00b0", [])).toEqual([
      ["project_set_image_pose", { image_id: 0, yaw_deg: -44.5 }],
    ]);
  });

  it("changes all selected photos when the row is one of them", () => {
    expect(editCommands(column("exposure"), rows[0], "1", [0, 2])).toEqual([
      ["project_set_image_photometric", { image_ids: [0, 2], exposure_offset_stops: 1 }],
    ]);
    expect(editCommands(column("exposure"), rows[0], "1", [1, 2])).toEqual([
      ["project_set_image_photometric", { image_ids: [0], exposure_offset_stops: 1 }],
    ]);
  });

  it("keeps values inside what the engine takes", () => {
    const args = (id: string, text: string) => editCommands(column(id), rows[0], text, [])?.[0][1];
    expect(args("priority", "99999")).toMatchObject({ blend_priority: 10000 });
    expect(args("tint", "4")).toMatchObject({ tint_offset: 1 });
    expect(args("warmth", "10")).toMatchObject({ kelvin_offset: -500 });
  });

  it("stores nothing for text without a number or the same value", () => {
    expect(editCommands(column("yaw"), rows[0], "left", [])).toBeNull();
    expect(editCommands(column("yaw"), rows[0], "30.001", [])).toBeNull();
    expect(column("priority").value(rows[0])).toBe(100);
    expect(column("exposure").value(rows[1])).toBe(1);
  });

  it("finds a free name for a group", () => {
    expect(newGroupName(["group 1", null, "group 3"])).toBe("group 2");
  });
});
