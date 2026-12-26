import { describe, expect, it } from "vite-plus/test";
import type { ProjectRigV1, StereoSettingsV1 } from "../../../../app/types";
import { defaultStereoDraft, describeStereoConfigWarning } from "./utils";

function makeRig(): ProjectRigV1 {
  return {
    version: 1,
    name: "rig",
    slots: [
      {
        id: "left",
        label: "Left",
        rotation_rig_from_cam: [
          [1, 0, 0],
          [0, 1, 0],
          [0, 0, 1],
        ],
        translation_rig: null,
        lock_rotation: true,
        lock_translation: true,
      },
      {
        id: "right",
        label: "Right",
        rotation_rig_from_cam: [
          [1, 0, 0],
          [0, 1, 0],
          [0, 0, 1],
        ],
        translation_rig: null,
        lock_rotation: true,
        lock_translation: true,
      },
    ],
    instances: [{ id: "capture0", slots: { left: 1, right: 2 } }],
  };
}

function makeStereo(overrides: Partial<StereoSettingsV1> = {}): StereoSettingsV1 {
  return {
    enabled: true,
    baseline_m: 0.064,
    left_slot_id: "left",
    right_slot_id: "right",
    convergence: {
      mode: "parallel",
      distance_m: null,
      yaw_offset_deg: null,
    },
    lock_seams_across_eyes: true,
    ...overrides,
  };
}

describe("rig-stereo utils", () => {
  it("chooses canonical left/right defaults from rig slots", () => {
    const stereo = defaultStereoDraft(makeRig());
    expect(stereo.left_slot_id).toBe("left");
    expect(stereo.right_slot_id).toBe("right");
    expect(stereo.enabled).toBe(true);
  });

  it("returns an error when stereo is enabled without a rig", () => {
    const warning = describeStereoConfigWarning(makeStereo(), null, 8000);
    expect(warning?.level).toBe("error");
    expect(warning?.message).toMatch(/requires a rig/i);
  });

  it("returns a warning for oversized baseline", () => {
    const warning = describeStereoConfigWarning(makeStereo({ baseline_m: 0.12 }), makeRig(), 8192);
    expect(warning?.level).toBe("warning");
    expect(warning?.message).toMatch(/comfortable IPD/i);
  });

  it("returns an error when instances miss either stereo slot assignment", () => {
    const rig = makeRig();
    rig.instances = [{ id: "capture0", slots: { left: 1 } }];
    const warning = describeStereoConfigWarning(makeStereo(), rig, 8192);
    expect(warning?.level).toBe("error");
    expect(warning?.message).toMatch(/must assign both stereo slots/i);
  });

  it("returns info when seam locking is disabled", () => {
    const warning = describeStereoConfigWarning(
      makeStereo({ lock_seams_across_eyes: false }),
      makeRig(),
      8192,
    );
    expect(warning?.level).toBe("info");
    expect(warning?.message).toMatch(/seam locking is disabled/i);
  });
});
