import type { PanobellaProjectV1, ProjectImageV1 } from "./app/types";
import type {
  AnnotationDocumentV1,
  ColorManagementSettingsV1,
  ControlPointAssistantSettingsV1,
  EditorStateV1,
  OutputSettingsV1,
  ParallaxSettingsV1,
  PhotometricSettingsV1,
  ProjectOptimizeV1,
} from "./app/types/editor";
import type { MetadataPlacementSettingsV1 } from "./app/types/metadata";

export type UiMode = "simple" | "advanced";

/**
 * Panel ids: the 12 static sidebar panels plus the
 * Panobella utility pages. Old workflow-era ids (`assistant`, `editor`,
 * `masking`, ...) keep working through the `normalizeUiTabId` shim.
 */
export type UiModeTabId =
  | "project_assistant"
  | "source_images"
  | "lens_settings"
  | "crop"
  | "mask"
  | "image_parameters"
  | "control_points"
  | "optimizer"
  | "exposure"
  | "project_settings"
  | "preview"
  | "metadata"
  | "create_panorama"
  | "batch_builder"
  | "batch_stitcher";

/**
 * `?tab=` shim: maps older ids and utility ids onto the current
 * panel list. Old tab content stays reachable — each mapping is the interim
 * host chosen for that surface.
 */
export function normalizeUiTabId(value: string | null | undefined): UiModeTabId {
  switch (value) {
    case "project_assistant":
    case "source_images":
    case "lens_settings":
    case "crop":
    case "mask":
    case "image_parameters":
    case "control_points":
    case "optimizer":
    case "exposure":
    case "project_settings":
    case "preview":
    case "metadata":
    case "create_panorama":
    case "batch_builder":
    case "batch_stitcher":
      return value;
    // retirements: the Diagnostics and Batch Center top-level
    // workspaces moved into their final hosts (Tools ▸ Panobella ▸
    // Diagnostics dialog; the Batch Stitcher surface).
    case "batch_center":
      return "batch_stitcher";
    // Legacy ids.
    case "assistant":
      return "project_assistant";
    case "lens_profiles":
      return "lens_settings";
    case "editor":
      // The Preview panel shows size and layers; the editor canvas
      // interim host moved to the Exposure surface (until E4's PE window).
      return "exposure";
    case "masking":
      // the Mask panel exists — the older masking id lands there.
      return "mask";
    case "retouch":
      return "image_parameters";
    case "photometric":
      return "exposure";
    case "export":
    case "create":
      return "create_panorama";
    // Utility ids: land on the closest panel.
    case "cp_table":
      return "control_points";
    case "panorama_editor":
    case "detail_viewer":
      return "preview";
    default:
      return "project_assistant";
  }
}

export function normalizeUiMode(value: string | null | undefined): UiMode {
  return value === "advanced" ? "advanced" : "simple";
}

function hasAnyRecordEntries(value: unknown): boolean {
  return (
    !!value && typeof value === "object" && Object.keys(value as Record<string, unknown>).length > 0
  );
}

type ProjectLike = Partial<PanobellaProjectV1> | null | undefined;
type ProjectImageLike = Partial<ProjectImageV1> | null | undefined;

function hasAdvancedSourceImageState(project: ProjectLike): boolean {
  const images = Array.isArray(project?.images) ? project.images : [];
  const metadataPlacementImages: Record<string, { enabled?: boolean }> =
    project?.metadata_placement?.images ?? {};

  return images.some((image: ProjectImageLike) => {
    const placement = metadataPlacementImages[String(image?.id)] ?? null;
    return !!(
      image?.viewpoint_correction ||
      Number(image?.wb_kelvin_offset ?? 0) !== 0 ||
      Number(image?.wb_tint_offset ?? 0) !== 0 ||
      image?.camera_metadata_override ||
      image?.exposure_group_id ||
      image?.wb_group_id ||
      placement?.enabled === false
    );
  });
}

function hasAdvancedMaskingState(project: ProjectLike): boolean {
  const cp: Partial<ControlPointAssistantSettingsV1> = project?.control_point_assistant ?? {};
  return !!(
    cp.exclude_from_mask_red ||
    Number(cp.mask_red_threshold ?? 128) !== 128 ||
    String(cp.sensitivity_preset ?? "default") !== "default" ||
    hasAnyRecordEntries(cp.exclusion_rects)
  );
}

function hasAdvancedPhotometricState(project: ProjectLike): boolean {
  const photometric: Partial<PhotometricSettingsV1> = project?.photometric ?? {};
  const optimize: Partial<ProjectOptimizeV1> = project?.optimize ?? {};
  const tonemap: Partial<NonNullable<PhotometricSettingsV1["tonemap"]>> = photometric.tonemap ?? {};
  const rawPreprocess: Partial<NonNullable<PhotometricSettingsV1["raw_preprocess"]>> =
    photometric.raw_preprocess ?? {};
  const usesDefaultSeam =
    photometric.seam_mode === "graphcut" &&
    photometric.seam_precision === -1 &&
    photometric.seam_mincut_band === 8;

  return !!(
    String(photometric.exposure_comp ?? "on") !== "on" ||
    String(photometric.exposure_mode ?? "scalar") !== "scalar" ||
    photometric.exposure_reference_id != null ||
    String(photometric.hdr_workflow ?? "none") !== "none" ||
    // New captures use source WB. Legacy defaults keep their existing mode.
    ![0, 5500].includes(Number(photometric.wb_kelvin ?? 5500)) ||
    Number(photometric.wb_tint ?? 0) !== 0 ||
    Number(tonemap.exposure ?? 0) !== 0 ||
    Number(tonemap.contrast ?? 1) !== 1 ||
    Number(tonemap.saturation ?? 1) !== 1 ||
    Number(tonemap.gamma ?? 2.2) !== 2.2 ||
    !!rawPreprocess.noise_reduction ||
    !!rawPreprocess.ca_removal ||
    // RAW preprocess upgrades (ADR-0013): serde defaults are "Legacy" both.
    String(rawPreprocess.noise_reduction_strength ?? "Legacy") !== "Legacy" ||
    String(rawPreprocess.ca_mode ?? "LegacyFixed") !== "LegacyFixed" ||
    !!rawPreprocess.highlight_recovery ||
    (String(photometric.seam_mode ?? "simple") !== "simple" && !usesDefaultSeam) ||
    Number(photometric.seam_priority_weight ?? 1) !== 1 ||
    // Rust default: seam_smoothness_weight = 0.1 (default_seam_smoothness_weight).
    Number(photometric.seam_smoothness_weight ?? 0.1) !== 0.1 ||
    String(photometric.mask_behavior ?? "transparent") !== "transparent" ||
    Number(photometric.vignetting_strength ?? 1) !== 1 ||
    String(optimize.vignetting ?? "off") !== "off" ||
    Number(optimize.vignetting_terms ?? 3) !== 3 ||
    Number(optimize.vignetting_lambda ?? 0.1) !== 0.1 ||
    String(optimize.ca ?? "off") !== "off" ||
    (optimize.optimize_poses ?? true) !== true ||
    !!optimize.optimize_viewpoint ||
    String(optimize.viewpoint_plane_axis ?? "z") !== "z" ||
    !!optimize.optimize_rolling_shutter ||
    !!optimize.rolling_shutter_default
  );
}

function hasAdvancedLensState(project: ProjectLike): boolean {
  return !!(
    (Array.isArray(project?.lens_profiles) && project.lens_profiles.length > 0) ||
    hasAnyRecordEntries(project?.lens_profile_bindings) ||
    hasAnyRecordEntries(project?.lens_group_camera_overrides) ||
    hasAnyRecordEntries(project?.lens_db_decisions)
  );
}

function hasAdvancedEditorState(project: ProjectLike): boolean {
  const editor: Partial<EditorStateV1> = project?.editor ?? {};
  const color: Partial<ColorManagementSettingsV1> = project?.color_management ?? {};
  const output: Partial<OutputSettingsV1> = project?.output ?? {};
  const parallax: Partial<ParallaxSettingsV1> = project?.parallax ?? {};
  const depthHints: Partial<NonNullable<ParallaxSettingsV1["depth_hints"]>> =
    parallax.depth_hints ?? {};
  const annotations: Partial<AnnotationDocumentV1> = project?.editor_ui?.annotations ?? {};

  return !!(
    String(project?.stitch_mode ?? "panorama") !== "panorama" ||
    !["spherical", "equirectangular", ""].includes(
      String(editor.projection ?? "spherical").toLowerCase(),
    ) ||
    Number(editor.view_offset_u ?? 0) !== 0 ||
    Number(editor.view_offset_v ?? 0) !== 0 ||
    color.enabled ||
    (color.ocio_config ?? null) ||
    String(color.view ?? "Unmanaged") !== "Unmanaged" ||
    String(output.ldr_profile ?? "auto") !== "auto" ||
    String(output.hdr_profile ?? "auto") !== "auto" ||
    String(parallax.mode ?? "off") !== "off" ||
    (Array.isArray(parallax.planes) && parallax.planes.length > 0) ||
    !!depthHints.enabled ||
    (Array.isArray(project?.straighten_constraints) && project.straighten_constraints.length > 0) ||
    hasAnyRecordEntries(project?.image_response_curves) ||
    hasAnyRecordEntries(project?.lens_group_response_curves) ||
    (Array.isArray(project?.response_curves) && project.response_curves.length > 0) ||
    (Array.isArray(annotations.layers) && annotations.layers.length > 0)
  );
}

function hasAdvancedAlignmentState(project: ProjectLike): boolean {
  const metadataPlacement: Partial<MetadataPlacementSettingsV1> = project?.metadata_placement ?? {};
  return !!(
    project?.rig ||
    project?.stereo?.enabled ||
    metadataPlacement.enabled === false ||
    metadataPlacement.auto_level === false ||
    String(metadataPlacement.already_positioned_mode ?? "auto") !== "auto" ||
    hasAdvancedSourceImageState(project)
  );
}

/**
 * Simple-mode escape-hatch indicators, surfaced inside the workspace panels
 * (Source Images / Preview) while the advanced state keeps working under the
 * Simple radio (whose layout behavior ships in E7).
 */
export type AdvancedIndicator = {
  id: string;
  label: string;
  detail: string;
  tab: UiModeTabId;
};

export function collectHiddenAdvancedIndicators(project: ProjectLike): AdvancedIndicator[] {
  const indicators: AdvancedIndicator[] = [];

  if (hasAdvancedAlignmentState(project)) {
    indicators.push({
      id: "alignment",
      label: "Alignment overrides active",
      detail:
        "Rig, stereo, metadata placement, or per-image grouping overrides stay active in Simple mode.",
      tab: "source_images",
    });
  }

  if (hasAdvancedMaskingState(project)) {
    indicators.push({
      id: "masking",
      label: "Masking rules active",
      detail:
        "Mask/control-point exclusion settings remain active while the Masking tab is hidden.",
      tab: "control_points",
    });
  }

  if (Array.isArray(project?.patches) && project.patches.length > 0) {
    indicators.push({
      id: "retouch",
      label: "Retouch patches active",
      detail: "Patch overlays still affect the result while Retouch is hidden.",
      tab: "image_parameters",
    });
  }

  if (hasAdvancedPhotometricState(project)) {
    indicators.push({
      id: "photometric",
      label: "Photometric tuning active",
      detail: "Exposure, HDR, seam, or optimization tweaks remain active in Simple mode.",
      tab: "exposure",
    });
  }

  if (hasAdvancedLensState(project)) {
    indicators.push({
      id: "lens",
      label: "Lens calibration state active",
      detail: "Lens profiles, overrides, or stored lens DB decisions are still applied.",
      tab: "lens_settings",
    });
  }

  if (hasAdvancedEditorState(project)) {
    indicators.push({
      id: "editor",
      label: "Advanced editor state active",
      detail:
        "Projection/output/color/parallax settings remain active even when advanced editor tools are hidden.",
      tab: "preview",
    });
  }

  return indicators;
}
