import { describe, expect, it } from "vite-plus/test";
import {
  clampFusionSigma,
  clampRollingShutter,
  defaultOptimizeDraft,
  parseFusionAlgorithm,
  parseHdrWorkflow,
  parseScanDirection,
  rollingShutterNotice,
  withRollingShutterEnabled,
} from "./utils";

describe("photometric utils", () => {
  it("creates a stable default optimize draft", () => {
    const draft = defaultOptimizeDraft();
    expect(draft.optimize_poses).toBe(true);
    expect(draft.rolling_shutter_default).toBeNull();
    expect(draft.vignetting).toBe("off");
  });

  it("clamps rolling shutter parameters before save", () => {
    const input = {
      ...defaultOptimizeDraft(),
      rolling_shutter_default: {
        enabled: true,
        scan_direction: "top_to_bottom" as const,
        yaw_rad: 1,
        pitch_rad: -1,
        roll_rad: 0.2,
      },
    };

    const clamped = clampRollingShutter(input);
    expect(clamped.rolling_shutter_default?.yaw_rad).toBe(0.5);
    expect(clamped.rolling_shutter_default?.pitch_rad).toBe(-0.5);
    expect(clamped.rolling_shutter_default?.roll_rad).toBe(0.2);
  });

  it("normalizes hdr workflow values", () => {
    expect(parseHdrWorkflow("merge_to_hdr")).toBe("merge_to_hdr");
    expect(parseHdrWorkflow("exposure_fusion")).toBe("exposure_fusion");
    expect(parseHdrWorkflow("unexpected")).toBe("none");
  });

  it("normalizes rolling shutter scan direction values", () => {
    expect(parseScanDirection("bottom_to_top")).toBe("bottom_to_top");
    expect(parseScanDirection("anything-else")).toBe("top_to_bottom");
  });

  it("reports rolling shutter warnings and errors", () => {
    const warnDraft = {
      ...defaultOptimizeDraft(),
      rolling_shutter_default: {
        enabled: true,
        scan_direction: "top_to_bottom" as const,
        yaw_rad: 0,
        pitch_rad: 0,
        roll_rad: 0,
      },
    };
    expect(rollingShutterNotice(warnDraft)?.level).toBe("warning");

    const errorDraft = {
      ...warnDraft,
      rolling_shutter_default: {
        ...warnDraft.rolling_shutter_default,
        yaw_rad: 0.31,
      },
    };
    expect(rollingShutterNotice(errorDraft)?.level).toBe("error");
  });

  it("toggles rolling shutter default state", () => {
    const base = defaultOptimizeDraft();
    const enabled = withRollingShutterEnabled(base, true);
    expect(enabled.rolling_shutter_default?.enabled).toBe(true);
    const disabled = withRollingShutterEnabled(enabled, false);
    expect(disabled.rolling_shutter_default).toBeNull();
  });
});

describe("exposure fusion sigma/algorithm utils", () => {
  it("clamps fusion sigma into the validated (0, 1] engine range", () => {
    expect(clampFusionSigma(0.4)).toBe(0.4);
    expect(clampFusionSigma(0)).toBe(0.01);
    expect(clampFusionSigma(-1)).toBe(0.01);
    expect(clampFusionSigma(2)).toBe(1);
    expect(clampFusionSigma(Number.NaN)).toBe(0.2);
  });

  it("parses the fusion algorithm strictly to the only existing variant", () => {
    expect(parseFusionAlgorithm("default")).toBe("default");
    expect(parseFusionAlgorithm("ptgui12")).toBe("default");
    expect(parseFusionAlgorithm("")).toBe("default");
  });
});
