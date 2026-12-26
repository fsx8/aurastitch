import { describe, expect, it } from "vite-plus/test";
import { clearCurrentMonitorOverride, setCurrentMonitorOverride } from "./monitorColor";

const basePreferences = {
  monitor_color_preview: {
    mode: "automatic",
    manual_profile: null,
    per_monitor_profiles: {
      alpha: "/profiles/alpha.icc",
    },
  },
} as any;

describe("monitor color helpers", () => {
  it("adds or replaces the current monitor override using a trimmed path", () => {
    expect(
      setCurrentMonitorOverride(basePreferences, "beta", "  /profiles/beta.icc  "),
    ).toMatchObject({
      monitor_color_preview: {
        per_monitor_profiles: {
          alpha: "/profiles/alpha.icc",
          beta: "/profiles/beta.icc",
        },
      },
    });
  });

  it("removes the current monitor override when the new value is blank", () => {
    expect(setCurrentMonitorOverride(basePreferences, "alpha", "   ")).toMatchObject({
      monitor_color_preview: {
        per_monitor_profiles: {},
      },
    });
  });

  it("clears the current monitor override explicitly", () => {
    expect(clearCurrentMonitorOverride(basePreferences, "alpha")).toMatchObject({
      monitor_color_preview: {
        per_monitor_profiles: {},
      },
    });
  });
});
