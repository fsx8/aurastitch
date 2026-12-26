import type {
  PhotometricSettingsV1,
  ProjectOptimizeV1,
  RollingShutterParamsV1,
  RollingShutterScanDirectionV1,
} from "../../../../app/types";

export type RollingShutterNotice = {
  level: "warning" | "error";
  message: string;
};

export function defaultOptimizeDraft(): ProjectOptimizeV1 {
  return {
    lens_grouping: "exif",
    focal_bin_mm: 0.5,
    optimize_poses: true,
    fixed_images: [],
    optimize_lens: false,
    optimize_distortion: false,
    optimize_principal_point: false,
    optimize_shift: false,
    optimize_viewpoint: false,
    viewpoint_plane_axis: "z",
    robust_loss: "huber",
    self_calib: "off",
    self_calib_iters: 5,
    optimize_rolling_shutter: false,
    rolling_shutter_default: null,
    vignetting: "off",
    vignetting_terms: 3,
    vignetting_lambda: 0.1,
    ca: "off",
    ca_model: "scale",
  };
}

function clamp(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(min, Math.min(max, value));
}

export function clampRollingShutter(optDraft: ProjectOptimizeV1): ProjectOptimizeV1 {
  const draft = { ...optDraft };
  const rollingShutter = draft.rolling_shutter_default;
  if (!rollingShutter || !rollingShutter.enabled) return draft;

  draft.rolling_shutter_default = {
    ...rollingShutter,
    yaw_rad: clamp(rollingShutter.yaw_rad, -0.5, 0.5),
    pitch_rad: clamp(rollingShutter.pitch_rad, -0.5, 0.5),
    roll_rad: clamp(rollingShutter.roll_rad, -0.5, 0.5),
  };
  return draft;
}

export function parseHdrWorkflow(
  value: string,
): NonNullable<PhotometricSettingsV1["hdr_workflow"]> {
  if (value === "merge_to_hdr" || value === "exposure_fusion") return value;
  return "none";
}

/**
 * Strict parse of the blend-then-merge selector ("Merge the blend
 * planes using:"): "true_hdr" | "exposure_fusion", empty string = off
 * (null — the serialized-skip default that keeps HDR blend planes as
 * output-only artifacts). Unknown values fall back to off so they can never
 * reach the project schema.
 */
export function parseHdrMergeUsing(
  value: string,
): NonNullable<PhotometricSettingsV1["hdr_merge_using"]> | null {
  if (value === "true_hdr" || value === "exposure_fusion") return value;
  return null;
}

/**
 * Strict parse of the exposure-fusion algorithm selector (`algorithm`). Only
 * "default" (the historical AuraStitch score path) exists today; anything else
 * falls back to it so an unknown wire value can never reach the project schema
 * (which rejects unknown enum values).
 */
export function parseFusionAlgorithm(
  value: string,
): NonNullable<PhotometricSettingsV1["exposure_fusion_algorithm"]> {
  return value === "default" ? "default" : "default";
}

/** Engine default for the fusion well-exposedness Gaussian (blend::score::WELL_EXPOSED_SIGMA). */
export const DEFAULT_EXPOSURE_FUSION_SIGMA = 0.2;

/** Clamp a user-entered fusion sigma into the validated engine range (0, 1]. */
export function clampFusionSigma(value: number): number {
  if (!Number.isFinite(value)) return DEFAULT_EXPOSURE_FUSION_SIGMA;
  return Math.max(0.01, Math.min(1, value));
}

export function parseScanDirection(value: string): RollingShutterScanDirectionV1 {
  return value === "bottom_to_top" ? "bottom_to_top" : "top_to_bottom";
}

export function withRollingShutterEnabled(
  optDraft: ProjectOptimizeV1,
  enabled: boolean,
): ProjectOptimizeV1 {
  if (!enabled) {
    return { ...optDraft, rolling_shutter_default: null };
  }

  const current = optDraft.rolling_shutter_default;
  const next: RollingShutterParamsV1 = {
    enabled: true,
    scan_direction: current?.scan_direction ?? "top_to_bottom",
    yaw_rad: current?.yaw_rad ?? 0,
    pitch_rad: current?.pitch_rad ?? 0,
    roll_rad: current?.roll_rad ?? 0,
  };

  return {
    ...optDraft,
    rolling_shutter_default: next,
  };
}

export function rollingShutterNotice(optDraft: ProjectOptimizeV1): RollingShutterNotice | null {
  const rollingShutter = optDraft.rolling_shutter_default;
  if (!rollingShutter || !rollingShutter.enabled) return null;

  const maxAbs = Math.max(
    Math.abs(rollingShutter.yaw_rad),
    Math.abs(rollingShutter.pitch_rad),
    Math.abs(rollingShutter.roll_rad),
  );
  if (maxAbs < 1e-9 && !optDraft.optimize_rolling_shutter) {
    return {
      level: "warning",
      message:
        "Rolling shutter is enabled but set to 0.00 rad. Enable optimization or enter a non-zero value.",
    };
  }

  if (maxAbs > 0.3) {
    return {
      level: "error",
      message:
        "Large rolling shutter parameters (> 0.3 rad across the frame). Model assumptions may not hold.",
    };
  }

  return null;
}

export { errorMessage } from "../../../../lib/errors";
