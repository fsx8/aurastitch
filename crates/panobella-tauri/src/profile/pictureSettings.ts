/** The deeper settings in the picture scenario: a project that starts with the
 * values of a new one, and the commands that change them. */

import type { PanobellaProjectV1, ProjectStateResponse } from "../app/types";
import { clone } from "./fixtures";
import type { MutableProfileData } from "./types";

type Args = Record<string, unknown>;
type Lens = PanobellaProjectV1["lens_groups"][number];

/** What `project_defaults` answers, as far as the groups look at it. */
export function newProjectSettings(project: PanobellaProjectV1): Partial<PanobellaProjectV1> {
  return {
    photometric: {
      exposure_comp: "on",
      exposure_mode: "scalar",
      exposure_reference_id: null,
      excluded_images: null,
      hdr_workflow: "none",
      hdr_merge_using: null,
      hdr_raw_motion_rejection: false,
      wb_kelvin: 0,
      wb_tint: 0,
      tonemap: null,
      raw_preprocess: null,
      response: "srgb",
      seam: "on",
      seam_mode: "graphcut",
      seam_align: true,
      seam_level: true,
      seam_precision: -1,
      seam_mincut_band: 8,
      seam_priority_weight: 1,
      seam_smoothness_weight: 0.1,
      seam_levels: 4,
      mask_behavior: "transparent",
      vignetting_strength: 1,
      deghost: "auto",
      blend: "multiband",
      multiband_levels: null,
      zero_overlap: false,
      exposure_fusion: false,
      exposure_fusion_auto: true,
      exposure_fusion_sigma: 0.2,
      exposure_fusion_single: false,
      localwarp: "off",
    } as unknown as PanobellaProjectV1["photometric"],
    optimize: null as unknown as PanobellaProjectV1["optimize"],
    lens_groups: [
      { id: "lens-1", kind: "PinholeRadtan", params: { k1: -0.021, k2: 0.004, k3: 0 } },
    ] as unknown as Lens[],
    lens_group_camera_overrides: {},
    lens_profile_bindings: {},
    lens_group_response_curves: {},
    image_response_curves: {},
    response_curves: [],
    stitch_mode: "panorama",
    planar: { transform_model: "homography", reference_image_id: null },
    parallax: { version: 1, mode: "off", planes: [] } as unknown as PanobellaProjectV1["parallax"],
    rig: null,
    stereo: null,
    patches: [],
    metadata_placement: {
      ...project.metadata_placement!,
      enabled: true,
      already_positioned_mode: "auto",
      auto_level: true,
      level_from_lines: true,
      images: {},
    },
    editor_ui: {
      ...project.editor_ui,
      annotations: { version: 1, layers: [] },
      overlays: { ...project.editor_ui.overlays, grid_enabled: false, horizon_enabled: false },
    },
  };
}

export function createPictureSettings(data: MutableProfileData) {
  const defaults = clone({ ...data.state.project, images: [] });
  const commit = (change: Partial<PanobellaProjectV1>): ProjectStateResponse => {
    const { undo } = data.state;
    data.state = {
      ...data.state,
      dirty: true,
      undo: { ...undo, undo_len: undo.undo_len + 1 },
      project: { ...data.state.project, ...change },
    };
    return data.state;
  };
  const place = (change: object) =>
    commit({ metadata_placement: { ...data.state.project.metadata_placement!, ...change } });
  const curveOf = (args: Args) =>
    args.selection_mode === "explicit"
      ? { explicit: { asset_id: String(args.asset_id) } }
      : (args.selection_mode as "auto" | "linear");

  return (cmd: string, args: Args): unknown => {
    const { project } = data.state;
    const lensId = String(args.lens_group_id);
    switch (cmd) {
      case "project_defaults":
        return clone(defaults);
      case "project_set_photometric":
        return commit({ photometric: args.settings as PanobellaProjectV1["photometric"] });
      case "project_set_optimize":
        return commit({ optimize: args.settings as PanobellaProjectV1["optimize"] });
      case "project_set_stitch_mode":
        return commit({ stitch_mode: args.stitch_mode as PanobellaProjectV1["stitch_mode"] });
      case "project_set_planar_settings":
        return commit({ planar: args.settings as PanobellaProjectV1["planar"] });
      case "project_set_parallax":
        return commit({ parallax: args.parallax as PanobellaProjectV1["parallax"] });
      case "project_set_rig":
        return commit({ rig: args.rig as PanobellaProjectV1["rig"] });
      case "project_set_stereo":
        return commit({ stereo: args.stereo as PanobellaProjectV1["stereo"] });
      case "project_set_metadata_placement_project_enabled":
        return place({ enabled: args.enabled });
      case "project_set_metadata_placement_auto_level":
        return place({ auto_level: args.enabled });
      case "project_set_metadata_placement_level_from_lines":
        return place({ level_from_lines: args.enabled });
      case "project_set_metadata_placement_already_positioned_mode":
        return place({ already_positioned_mode: args.mode });
      case "project_apply_white_balance_dropper":
        return commit({ photometric: { ...project.photometric, wb_kelvin: 6100, wb_tint: 0.02 } });
      case "project_auto_detect_brackets":
        return commit({
          images: project.images.map((photo, index) => ({
            ...photo,
            bracket_id: `series-${index >> 1}`,
          })),
        });
      case "project_lens_group_set_model":
        return commit({
          lens_groups: project.lens_groups.map((lens) =>
            lens.id === lensId
              ? ({
                  ...lens,
                  kind: args.model === "pinhole-radtan" ? "PinholeRadtan" : "FisheyeEquidistant",
                  params: {
                    ...lens.params,
                    fisheye: {
                      fov_deg: args.fov_deg,
                      format: args.circle_format === "fullframe" ? "Fullframe" : "Circular",
                    },
                  },
                } as unknown as Lens)
              : lens,
          ),
        });
      case "project_set_lens_group_response_curve":
        return commit({
          lens_group_response_curves: {
            ...project.lens_group_response_curves,
            [lensId]: curveOf(args),
          },
        });
      case "project_set_image_response_curve":
        return commit({
          image_response_curves: {
            ...project.image_response_curves,
            [String(args.image_id)]: curveOf(args),
          },
        });
      case "project_set_annotations":
        return commit({
          editor_ui: { ...project.editor_ui, annotations: args.annotations as never },
        });
      default:
        return undefined;
    }
  };
}
