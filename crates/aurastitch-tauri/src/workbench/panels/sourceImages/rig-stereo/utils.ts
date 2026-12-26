import type { ProjectRigV1, StereoSettingsV1 } from "../../../../app/types";

export type StereoConfigWarning = {
  level: "info" | "warning" | "error";
  message: string;
};

export function defaultStereoDraft(rig: ProjectRigV1 | null): StereoSettingsV1 {
  const slots = rig?.slots ?? [];
  const left = slots.find((slot) => slot.id === "left")?.id ?? slots[0]?.id ?? "left";
  const right =
    slots.find((slot) => slot.id === "right")?.id ??
    slots.find((slot) => slot.id !== left)?.id ??
    slots[1]?.id ??
    (left === "right" ? "left" : "right");
  return {
    enabled: true,
    baseline_m: 0.064,
    left_slot_id: left,
    right_slot_id: right,
    convergence: {
      mode: "parallel",
      distance_m: null,
      yaw_offset_deg: null,
    },
    lock_seams_across_eyes: true,
  };
}

export function describeStereoConfigWarning(
  stereo: StereoSettingsV1 | null,
  rig: ProjectRigV1 | null,
  outputWidth: number | null | undefined,
): StereoConfigWarning | null {
  if (!stereo || !stereo.enabled) return null;
  if (!rig) {
    return {
      level: "error",
      message: "Stereo rendering requires a rig with left/right slot assignments.",
    };
  }
  if (!Number.isFinite(stereo.baseline_m) || stereo.baseline_m <= 0) {
    return { level: "error", message: "Baseline/IPD must be a positive finite value." };
  }
  if (!stereo.left_slot_id || !stereo.right_slot_id) {
    return {
      level: "error",
      message: "Choose both left and right rig slots before enabling stereo.",
    };
  }
  if (stereo.left_slot_id === stereo.right_slot_id) {
    return { level: "error", message: "Left and right eyes must use different rig slots." };
  }

  const slotIds = new Set((rig.slots ?? []).map((slot) => slot.id));
  if (!slotIds.has(stereo.left_slot_id) || !slotIds.has(stereo.right_slot_id)) {
    return { level: "error", message: "The current rig is missing one or both stereo slot ids." };
  }

  if (
    (rig.instances ?? []).some(
      (instance) =>
        instance.slots?.[stereo.left_slot_id] == null ||
        instance.slots?.[stereo.right_slot_id] == null,
    )
  ) {
    return { level: "error", message: "Every rig instance must assign both stereo slots." };
  }

  let yawDispDeg = (2 * Math.atan(0.5 * stereo.baseline_m) * 180) / Math.PI;
  if ((stereo.convergence?.mode ?? "parallel") === "toe_in") {
    const yawOffset = stereo.convergence?.yaw_offset_deg;
    if (yawOffset != null) {
      if (!Number.isFinite(yawOffset) || yawOffset < 0) {
        return { level: "error", message: "Toe-in yaw offset must be finite and >= 0 degrees." };
      }
      yawDispDeg = Math.max(0, 2 * yawOffset);
    } else {
      const distance = stereo.convergence?.distance_m;
      if (distance == null || !Number.isFinite(distance) || distance <= 0) {
        return {
          level: "error",
          message: "Toe-in convergence needs a positive distance or an explicit yaw offset.",
        };
      }
      yawDispDeg = (2 * Math.atan((0.5 * stereo.baseline_m) / distance) * 180) / Math.PI;
    }
  }

  if (stereo.baseline_m > 0.09) {
    return {
      level: "warning",
      message: `Baseline is ${(stereo.baseline_m * 1000).toFixed(1)} mm, which is larger than a typical comfortable IPD.`,
    };
  }

  const pxDisp = outputWidth && outputWidth > 0 ? (yawDispDeg * outputWidth) / 360 : 0;
  if (pxDisp > 200) {
    return {
      level: "warning",
      message: `Estimated disparity is high (~${pxDisp.toFixed(0)} px). Reduce baseline or increase convergence distance.`,
    };
  }

  if (!stereo.lock_seams_across_eyes) {
    return {
      level: "info",
      message: "Seam locking is disabled, so the two eyes may choose different seams.",
    };
  }

  return null;
}
