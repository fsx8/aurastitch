import { describe, expect, it } from "vite-plus/test";
import { computeEffectiveKeymap, emptyKeymapOverrides } from "../shortcuts/keymap";
import { builtinCommands } from "./builtin";

describe("builtin commands", () => {
  it("can enumerate all commands with unique ids", () => {
    const cmds = builtinCommands();
    expect(cmds.length).toBeGreaterThan(0);

    const ids = new Set<string>();
    for (const c of cmds) {
      expect(c.id).toMatch(/\S/);
      expect(c.title).toMatch(/\S/);
      expect(c.category).toMatch(/\S/);
      expect(ids.has(c.id)).toBe(false);
      ids.add(c.id);
    }
  });

  it("File > Export PTGui Project runs the PTGui export action", () => {
    const cmd = builtinCommands().find((c) => c.id === "project.export_ptgui");
    expect(cmd?.title).toBe("Export PTGui Project...");
    let ran = 0;
    void cmd?.run({ actions: { export_ptgui: () => (ran += 1) } } as never);
    expect(ran).toBe(1);
  });

  it("default shortcuts have no conflicts", () => {
    const cmds = builtinCommands();
    const effective = computeEffectiveKeymap(cmds, emptyKeymapOverrides());
    expect(effective.defaultConflicts).toEqual([]);
    expect(effective.keyToCommand["Mod+K"]).toBe("app.command_palette");
  });
});
