/** What a project has different from a new one, group by group, and the
 * commands that take it back. Defaults are those of `project_defaults`, not
 * those for fields that a file does not name. */

import type { PanobellaProjectV1 } from "../../../app/types";
import { k } from "../../../i18n";
import { defaultOptimizeDraft } from "../../panels/exposure/photometric/utils";
import type { PictureGroup } from "../pictureState";

export type SettingsGroup = Exclude<PictureGroup, "export" | "batch">;

export type Change = {
  /** Key for `tr`; several fields can share one name. */
  name: string;
  /** No control of this window shows it. */
  listed?: true;
};

export type GroupChanges = {
  changes: Change[];
  /** Run as one undo step. */
  back: Array<[command: string, args: Record<string, unknown>]>;
};

type Values = Record<string, unknown>;
type Fields = Record<string, Change>;

const own = (name: string): Change => ({ name });
const listed = (name: string): Change => ({ name, listed: true });

const FUSION = own(k("Mixed exposures"));
const GHOSTS = listed(k("Fine settings for moving things"));
const WARP = listed(k("Local bending of the photos"));
const SEAM_START = listed(k("Fine settings of the seams"));
const HOLES = listed(k("Filled gaps"));
const CORNERS = own(k("Dark corners"));
const CORNERS_FINE = listed(k("Fine settings for dark corners"));
const VIEWPOINT = own(k("Photos from another place"));
const SHUTTER = own(k("Rolling shutter"));
const DISTORTION = own(k("Lens distortion"));
const FRINGES = own(k("Colour fringes"));
const LENS_GROUPING = listed(k("How photos share a lens"));

export const PHOTOMETRIC: Record<"colour" | "blending", Fields> = {
  colour: {
    wb_kelvin: own(k("White balance")),
    wb_tint: own(k("White balance")),
    exposure_comp: own(k("Matching the brightness")),
    exposure_mode: own(k("Matching the colours")),
    exposure_reference_id: own(k("Photo to match to")),
    excluded_images: own(k("Photos that keep their brightness")),
    vignetting_strength: CORNERS,
    hdr_workflow: own(k("Exposure series")),
    hdr_merge_using: own(k("Exposure series")),
    hdr_raw_motion_rejection: own(k("Exposure series")),
    tonemap: own(k("Tone")),
    raw_preprocess: own(k("RAW files")),
    response: listed(k("Fitted camera curve")),
    saturation_threshold: listed(k("Limit for blown-out areas")),
  },
  blending: {
    blend: own(k("Transition")),
    seam_level: own(k("Along the seams")),
    seam_align: own(k("Along the seams")),
    deghost: own(k("Moving things")),
    exposure_fusion: FUSION,
    exposure_fusion_auto: FUSION,
    exposure_fusion_sigma: FUSION,
    exposure_fusion_single: FUSION,
    exposure_fusion_algorithm: listed(k("Mixed exposures")),
    zero_overlap: own(k("Hard cut at the seams")),
    seam_priority_weight: own(k("Seam placement")),
    seam_smoothness_weight: own(k("Seam placement")),
    feather_radius: listed(k("Softness of the transition")),
    multiband_levels: listed(k("Softness of the transition")),
    seam_precision: listed(k("Precision of the seams")),
    seam_levels: SEAM_START,
    seam_init: listed(k("Start of the seam search")),
    seam_mincut_band: listed(k("Refined strip along the seams")),
    localwarp: WARP,
    overlap_min: WARP,
    flow_pairs_max: WARP,
    flow_res: WARP,
    flow_algo: WARP,
    flow_max_mag_px: WARP,
    flow_sample_step: WARP,
    flow_patch_radius: WARP,
    flow_conf_min: WARP,
    flow_texture_grad_min: WARP,
    mesh_nx: WARP,
    mesh_ny: WARP,
    mesh_fit_iterations: WARP,
    mesh_fit_step: WARP,
    mesh_lambda_smooth: WARP,
    mesh_lambda_mag: WARP,
    mesh_max_disp_px: WARP,
    mesh_conf_min: WARP,
    deghost_preset: GHOSTS,
    ghost_res: GHOSTS,
    deghost_mode: GHOSTS,
    deghost_bias_weight: GHOSTS,
    deghost_smooth_radius: GHOSTS,
    deghost_min_views: GHOSTS,
    deghost_threshold: GHOSTS,
    deghost_dev_max: GHOSTS,
    deghost_texture_grad_min: GHOSTS,
    hole_fill: HOLES,
    hole_fill_iterations: HOLES,
    hole_fill_max_area: HOLES,
  },
};

export const OPTIMIZE: Record<"colour" | "alignment" | "lens", Fields> = {
  colour: {
    vignetting: CORNERS,
    vignetting_terms: CORNERS,
    vignetting_lambda: CORNERS,
    vignetting_anchor_weight: CORNERS_FINE,
    vignetting_smoothness_weight: CORNERS_FINE,
    vignetting_monotone_weight: CORNERS_FINE,
    vignetting_endlimit: CORNERS_FINE,
    vignetting_endlimit_weight: CORNERS_FINE,
  },
  alignment: {
    optimize_poses: own(k("Moving the photos")),
    fixed_images: own(k("Photo that stays fixed")),
    excluded_images: own(k("Photos that stay where they are")),
    level_second_pass: own(k("Levelling")),
    optimize_viewpoint: VIEWPOINT,
    viewpoint_plane_axis: VIEWPOINT,
    viewpoint_modes: VIEWPOINT,
    optimize_rolling_shutter: SHUTTER,
    rolling_shutter_default: SHUTTER,
    robust_loss: listed(k("Weight of bad points")),
    optimize_lens: own(k("Focal length")),
    self_calib: own(k("Focal length")),
    self_calib_iters: listed(k("Focal length")),
    optimize_distortion: DISTORTION,
    optimize_principal_point: DISTORTION,
    optimize_shift: DISTORTION,
    lens_regularization: listed(k("Lens distortion")),
  },
  lens: {
    lens_grouping: LENS_GROUPING,
    focal_bin_mm: LENS_GROUPING,
    ca: FRINGES,
    ca_model: FRINGES,
  },
};

/** The fields of the serialized defaults that the settings type leaves out. */
const OPTIMIZE_DEFAULTS: Values = {
  ...defaultOptimizeDraft(),
  lens_regularization: { k_sigma: 0.2, pp_sigma_px: 100, f_sigma: 0.2 },
  vignetting_anchor_weight: 64,
  vignetting_smoothness_weight: 0.01,
  vignetting_monotone_weight: 64,
  vignetting_endlimit: 0.25,
  vignetting_endlimit_weight: 64,
};

/** Placement of the photos before the solve: field, command, its argument. */
const PLACEMENT: Array<[field: string, command: string, argument: string, change: Change]> = [
  ["enabled", "project_enabled", "enabled", own(k("Start from the camera's sensors"))],
  ["already_positioned_mode", "already_positioned_mode", "mode", own(k("Photos roughly in place"))],
  ["auto_level", "auto_level", "enabled", own(k("Levelling"))],
  ["level_from_lines", "level_from_lines", "enabled", own(k("Levelling"))],
];

export function groupChanges(
  group: SettingsGroup,
  project: PanobellaProjectV1,
  defaults: PanobellaProjectV1 | null,
): GroupChanges {
  const changes: Change[] = [];
  const back: GroupChanges["back"] = [];
  const found = (change: Change) => {
    if (changes.some((known) => known.name === change.name && known.listed === change.listed)) {
      return;
    }
    changes.push(change);
  };
  if (!defaults) return { changes, back };

  if (group === "colour" || group === "blending") {
    const now = project.photometric as unknown as Values;
    const start = defaults.photometric as unknown as Values;
    const patch = differing(PHOTOMETRIC[group], now, start, found);
    if (patch) back.push(["project_set_photometric", { settings: { ...now, ...patch } }]);
  }
  if (group !== "blending" && project.optimize) {
    const now = project.optimize as unknown as Values;
    const start = { ...OPTIMIZE_DEFAULTS, ...(defaults.optimize as Values | null) };
    const patch = differing(OPTIMIZE[group], now, start, found);
    if (patch) back.push(["project_set_optimize", { settings: { ...now, ...patch } }]);
  }

  if (group === "colour") {
    const now = project.color_management;
    if (now && defaults.color_management && !same(now, defaults.color_management)) {
      found(listed(k("Colour configuration (OCIO)")));
      back.push(["project_set_color_management", { settings: defaults.color_management }]);
    }
  }

  if (group === "blending") {
    // Drawn work: listed, but only "Undo" and the project file take it away.
    if ((project.patches ?? []).length > 0) found(listed(k("Retouched places")));
  }

  if (group === "alignment") {
    const now = (project.metadata_placement ?? {}) as unknown as Values;
    const start = (defaults.metadata_placement ?? {}) as unknown as Values;
    for (const [field, command, argument, change] of PLACEMENT) {
      const before = start[field] ?? (field === "already_positioned_mode" ? "auto" : true);
      if (same(now[field] ?? before, before)) continue;
      found(change);
      back.push([`project_set_metadata_placement_${command}`, { [argument]: before }]);
    }
    const mode = defaults.stitch_mode ?? "panorama";
    if ((project.stitch_mode ?? "panorama") !== mode) {
      found(own(k("Kind of panorama")));
      back.push(["project_set_stitch_mode", { stitch_mode: mode }]);
    }
    if (project.parallax && usesParallax(project)) {
      found(own(k("Flat areas at their own distance")));
      back.push([
        "project_set_parallax",
        { parallax: { ...project.parallax, ...defaults.parallax, mode: "off", planes: [] } },
      ]);
    }
    if (project.rig) {
      found(own(k("Camera rig")));
      back.push(["project_set_rig", { rig: null }]);
    }
    if (project.stereo?.enabled) {
      found(own(k("Stereo")));
      back.push(["project_set_stereo", { stereo: null }]);
    }
    const { sequence } = project as { sequence?: unknown };
    if (sequence) found(listed(k("Sequence lock")));
  }

  if (group === "lens") {
    for (const [id, camera] of Object.entries(project.lens_group_camera_overrides ?? {})) {
      if (!camera) continue;
      found(own(k("Camera")));
      back.push([
        "project_set_lens_group_camera_override",
        { lens_group_id: id, override_value: null },
      ]);
    }
    for (const [id, curve] of Object.entries(project.lens_group_response_curves ?? {})) {
      if (curve === "auto") continue;
      found(own(k("Camera curve")));
      back.push([
        "project_set_lens_group_response_curve",
        { lens_group_id: id, selection_mode: "auto", asset_id: null },
      ]);
    }
    for (const [id, curve] of Object.entries(project.image_response_curves ?? {})) {
      if (curve === "auto") continue;
      found(own(k("Camera curve")));
      back.push([
        "project_set_image_response_curve",
        { image_id: Number(id), selection_mode: "auto", asset_id: null },
      ]);
    }
    if (Object.keys(project.lens_profile_bindings ?? {}).length > 0) {
      found(own(k("Lens profile")));
    }
  }
  return { changes, back };
}

export function usesParallax(project: PanobellaProjectV1): boolean {
  const { parallax } = project;
  return Boolean(
    parallax &&
    ((parallax.mode ?? "off") !== "off" ||
      (parallax.planes ?? []).length > 0 ||
      parallax.depth_hints?.enabled),
  );
}

/** The values to go back to, or null when nothing differs. */
function differing(
  fields: Fields,
  now: Values,
  start: Values,
  found: (change: Change) => void,
): Values | null {
  const patch: Values = {};
  for (const [field, change] of Object.entries(fields)) {
    const before = start[field] ?? null;
    const value = now[field] ?? null;
    // A field that only one side knows has its own default there.
    if (value === null || same(value, before)) continue;
    if (before === null && isNothing(value)) continue;
    found(change);
    patch[field] = before;
  }
  return Object.keys(patch).length > 0 ? patch : null;
}

const isNothing = (value: unknown) =>
  value === false || value === 0 || value === "off" || isEmpty(value);
const isEmpty = (value: unknown) =>
  typeof value === "object" && value !== null && Object.keys(value).length === 0;

/** Equal as settings: numbers that were rounded to 32 bits, and any order of
 * the fields. */
function same(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (a == null || b == null) return (a ?? b) == null || isEmpty(a ?? b);
  if (typeof a === "number" && typeof b === "number") {
    return Math.abs(a - b) <= 1e-6 * Math.max(1, Math.abs(a), Math.abs(b));
  }
  if (typeof a !== "object" || typeof b !== "object") return false;
  const x = a as Values;
  const y = b as Values;
  return [...new Set([...Object.keys(x), ...Object.keys(y)])].every((key) => same(x[key], y[key]));
}
