/** What counts as changed, and that taking it back gives the defaults. */

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";
import type { PanobellaProjectV1 } from "../../../app/types";
import { newProjectSettings } from "../../../profile/pictureSettings";
import { makeState } from "../../../test/appTestHarness";
import { defaultOptimizeDraft } from "../../panels/exposure/photometric/utils";
import { groupChanges, OPTIMIZE, PHOTOMETRIC, type SettingsGroup } from "./changed";

const GROUPS: SettingsGroup[] = ["colour", "blending", "alignment", "lens"];

function newProject(): PanobellaProjectV1 {
  const { project } = makeState([{ path: "/a.jpg", enabled: true }]);
  return { ...project, ...newProjectSettings(project) };
}
const defaults = newProject();

/** Another value of the same kind. */
function other(value: unknown): unknown {
  if (typeof value === "boolean") return !value;
  if (typeof value === "number") return value + 1;
  return "something else";
}

const rust = (file: string, struct: string): string[] => {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const source = fs.readFileSync(
    path.resolve(here, "../../../../../panobella-project/src", file),
    "utf8",
  );
  const body = source.split(`pub struct ${struct} {`)[1].split("\n}")[0];
  return [...body.matchAll(/^ {4}pub (\w+):/gm)].map((match) => match[1]);
};

describe("changes of a group", () => {
  it("has none in a new project, and none before the defaults are known", () => {
    for (const group of GROUPS) {
      expect(groupChanges(group, newProject(), defaults)).toEqual({ changes: [], back: [] });
      const changed = { ...newProject(), rig: {} } as unknown as PanobellaProjectV1;
      expect(groupChanges(group, changed, null).changes).toEqual([]);
    }
  });

  it("takes an untouched solve section for what the engine does without one", () => {
    const project = { ...newProject(), optimize: defaultOptimizeDraft() };
    for (const group of GROUPS) expect(groupChanges(group, project, defaults).changes).toEqual([]);
  });

  it("does not take the rounding of 32 bits for a change", () => {
    const project = newProject();
    project.photometric = { ...project.photometric, seam_smoothness_weight: Math.fround(0.1) };
    expect(groupChanges("blending", project, defaults).changes).toEqual([]);
  });

  for (const group of ["colour", "blending"] as const) {
    it.each(Object.keys(PHOTOMETRIC[group]))(`${group}: photometric.%s`, (field) => {
      const start = defaults.photometric as unknown as Record<string, unknown>;
      const project = newProject();
      project.photometric = { ...project.photometric, [field]: other(start[field]) };
      const { changes, back } = groupChanges(group, project, defaults);
      expect(changes).toEqual([PHOTOMETRIC[group][field]]);
      expect(back).toEqual([
        [
          "project_set_photometric",
          { settings: { ...project.photometric, [field]: start[field] ?? null } },
        ],
      ]);
      for (const elsewhere of GROUPS) {
        if (elsewhere !== group) {
          expect(groupChanges(elsewhere, project, defaults).changes).toEqual([]);
        }
      }
    });
  }

  for (const group of ["colour", "alignment", "lens"] as const) {
    it.each(Object.keys(OPTIMIZE[group]))(`${group}: optimize.%s`, (field) => {
      const start = defaultOptimizeDraft() as unknown as Record<string, unknown>;
      const project = newProject();
      project.optimize = {
        ...defaultOptimizeDraft(),
        [field]: field === "fixed_images" ? [2] : other(start[field]),
      } as PanobellaProjectV1["optimize"];
      const { changes, back } = groupChanges(group, project, defaults);
      expect(changes).toEqual([OPTIMIZE[group][field]]);
      const [[command, args]] = back;
      expect(command).toBe("project_set_optimize");
      const after = { ...newProject(), optimize: args.settings } as PanobellaProjectV1;
      expect(groupChanges(group, after, defaults).changes).toEqual([]);
    });
  }

  it("knows every field of the engine", () => {
    // Seams and Masks have their own way back.
    const elsewhere = ["seam", "seam_mode", "mask_behavior"];
    expect(
      [
        ...Object.keys(PHOTOMETRIC.colour),
        ...Object.keys(PHOTOMETRIC.blending),
        ...elsewhere,
      ].sort(),
    ).toEqual(rust("photometric.rs", "PhotometricSettingsV1").sort());
    expect(Object.values(OPTIMIZE).flatMap(Object.keys).sort()).toEqual(
      rust("optimize.rs", "ProjectOptimizeV1").sort(),
    );
  });

  it.each([
    ["enabled", false, "project_enabled", { enabled: true }],
    ["auto_level", false, "auto_level", { enabled: true }],
    ["level_from_lines", false, "level_from_lines", { enabled: true }],
    ["already_positioned_mode", "on", "already_positioned_mode", { mode: "auto" }],
  ])("alignment: metadata_placement.%s", (field, value, command, args) => {
    const project = newProject();
    project.metadata_placement = { ...project.metadata_placement!, [field]: value };
    const { changes, back } = groupChanges("alignment", project, defaults);
    expect(changes).toHaveLength(1);
    expect(back).toEqual([[`project_set_metadata_placement_${command}`, args]]);
  });

  it.each([
    ["stitch_mode", "planar_mosaic", "project_set_stitch_mode", { stitch_mode: "panorama" }],
    ["rig", { cameras: [] }, "project_set_rig", { rig: null }],
    ["stereo", { enabled: true }, "project_set_stereo", { stereo: null }],
    [
      "parallax",
      { version: 1, mode: "planes", planes: [{}] },
      "project_set_parallax",
      { parallax: { version: 1, mode: "off", planes: [] } },
    ],
  ])("alignment: %s", (field, value, command, args) => {
    const project = { ...newProject(), [field]: value } as unknown as PanobellaProjectV1;
    const { changes, back } = groupChanges("alignment", project, defaults);
    expect(changes).toHaveLength(1);
    expect(back).toEqual([[command, args]]);
  });

  it("lens: cameras and curves go back one by one", () => {
    const project = {
      ...newProject(),
      lens_group_camera_overrides: { a: { camera_make: "X" } },
      lens_group_response_curves: { a: "linear" },
      image_response_curves: { 3: "linear" },
    } as unknown as PanobellaProjectV1;
    const { changes, back } = groupChanges("lens", project, defaults);
    expect(changes.map(({ name }) => name)).toEqual(["Camera", "Camera curve"]);
    expect(back).toEqual([
      ["project_set_lens_group_camera_override", { lens_group_id: "a", override_value: null }],
      [
        "project_set_lens_group_response_curve",
        { lens_group_id: "a", selection_mode: "auto", asset_id: null },
      ],
      ["project_set_image_response_curve", { image_id: 3, selection_mode: "auto", asset_id: null }],
    ]);
  });

  it("does not call an automatic choice a change", () => {
    const project = {
      ...newProject(),
      lens_group_camera_overrides: { a: null },
      lens_group_response_curves: { a: "auto" },
      image_response_curves: { 3: "auto" },
    } as unknown as PanobellaProjectV1;
    expect(groupChanges("lens", project, defaults)).toEqual({ changes: [], back: [] });
  });

  it("lists retouched places without offering to remove them", () => {
    const project = { ...newProject(), patches: [{}] } as unknown as PanobellaProjectV1;
    const { changes, back } = groupChanges("blending", project, defaults);
    expect(changes).toEqual([{ name: "Retouched places", listed: true }]);
    expect(back).toEqual([]);
  });
});
