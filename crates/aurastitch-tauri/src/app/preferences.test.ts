import { describe, expect, it } from "vitest";
import { normalizePreferences } from "./preferences";
import type { PreferencesV1 } from "./types";

describe("which main window", () => {
  it("is the Picture window unless the panels were chosen", () => {
    expect(normalizePreferences(null).classic_window).toBe(false);
    expect(normalizePreferences(null).ui_mode).toBe("simple");
    // Files written while the Picture window was opt-in hold `picture_window: false`.
    const old = { picture_window: false } as unknown as PreferencesV1;
    expect(normalizePreferences(old).classic_window).toBe(false);
    expect(normalizePreferences({ ...old, classic_window: true }).classic_window).toBe(true);
  });
});
