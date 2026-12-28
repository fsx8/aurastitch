import { describe, expect, it } from "vite-plus/test";
import { planMultiRowCapture } from "./shootingPlan";

/**
 * Closed-form pins for the shooting-plan math: with overlap fraction
 * o, n shots advance fov×(1−o) per step and cover 1+(n−1)×step degrees.
 */
describe("shooting plan", () => {
  it("computes the closed-form 2×2 grid for 90×50 coverage", () => {
    const plan = planMultiRowCapture({
      hfovDeg: 60,
      vfovDeg: 40,
      coverageHDeg: 90,
      coverageVDeg: 50,
      overlapPct: 25,
      stagger: false,
    });
    // Yaw: step 45, need 1 + 30/45 → 2 columns. Pitch: step 30, need
    // 1 + 10/30 → 2 rows. Centers symmetric around 0.
    expect(plan.yawStepDeg).toBeCloseTo(45, 6);
    expect(plan.pitchStepDeg).toBeCloseTo(30, 6);
    expect(plan.rows).toHaveLength(2);
    for (const row of plan.rows) {
      expect(row.columns).toBe(2);
      expect(row.yawStartDeg).toBeCloseTo(-22.5, 6);
    }
    expect(plan.rows[0].pitchDeg).toBeCloseTo(-15, 6);
    expect(plan.rows[1].pitchDeg).toBeCloseTo(15, 6);
    expect(plan.shotCount).toBe(4);
    // The plan's coverage actually meets the target: first shot spans
    // [yawStart − hfov/2, yawStart + hfov/2] and each advance is the step.
    const coveredH = plan.rows[0].columns * plan.yawStepDeg + (60 - 45);
    expect(coveredH).toBeGreaterThanOrEqual(90);
  });

  it("keeps a single shot when coverage fits inside one frame", () => {
    const plan = planMultiRowCapture({
      hfovDeg: 90,
      vfovDeg: 60,
      coverageHDeg: 60,
      coverageVDeg: 45,
      overlapPct: 25,
      stagger: false,
    });
    expect(plan.rows).toHaveLength(1);
    expect(plan.rows[0].columns).toBe(1);
    expect(plan.shotCount).toBe(1);
    expect(plan.rows[0].yawStartDeg).toBe(0);
    expect(plan.rows[0].pitchDeg).toBe(0);
  });

  it("staggers odd rows by half a yaw step when requested", () => {
    const plan = planMultiRowCapture({
      hfovDeg: 60,
      vfovDeg: 40,
      coverageHDeg: 90,
      coverageVDeg: 50,
      overlapPct: 25,
      stagger: true,
    });
    expect(plan.rows[1].yawStartDeg - plan.rows[0].yawStartDeg).toBeCloseTo(22.5, 6);
  });
});
