import { describe, expect, it } from "vite-plus/test";
import { computeEffectiveKeymap, emptyKeymapOverrides, loadKeymapOverrides } from "./keymap";

describe("keymap", () => {
  it("applies per-key overrides and unbinds", () => {
    const commands = [
      { id: "a", defaultShortcuts: ["Mod+K"] },
      { id: "b", defaultShortcuts: ["Mod+J"] },
    ];

    const base = computeEffectiveKeymap(commands, emptyKeymapOverrides());
    expect(base.keyToCommand["Mod+K"]).toBe("a");

    const km = {
      version: 1 as const,
      overrides: {
        "Mod+K": "b",
        "Mod+J": null,
      },
    };

    const effective = computeEffectiveKeymap(commands, km);
    expect(effective.keyToCommand["Mod+K"]).toBe("b");
    expect(effective.keyToCommand["Mod+J"]).toBeUndefined();
  });

  it("detects default shortcut conflicts with stable winner", () => {
    const commands = [
      { id: "first", defaultShortcuts: ["Mod+K"] },
      { id: "second", defaultShortcuts: ["Mod+K"] },
    ];
    const effective = computeEffectiveKeymap(commands, emptyKeymapOverrides());
    expect(effective.keyToCommand["Mod+K"]).toBe("first");
    expect(effective.defaultConflicts.length).toBe(1);
    expect(effective.defaultConflicts[0]?.combo).toBe("Mod+K");
  });

  it("loads legacy override format and normalizes combos", () => {
    const storage = {
      getItem: () => JSON.stringify({ "mod+k": "cmd", "Shift+bad": 123, "Ctrl+K": null }),
    };

    const km = loadKeymapOverrides(storage);
    expect(km.version).toBe(1);
    expect(km.overrides["Mod+K"]).toBe("cmd");
    expect(km.overrides["Ctrl+K"]).toBe(null);
  });
});
