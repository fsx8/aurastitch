export type CropRect = { x: number; y: number; width: number; height: number };

export type ProjectionSettingsV1 = {
  equirectangular_compression?: number | null;
  cylindrical_compression?: number | null;
  mercator_compression?: number | null;
  vedutismo_compression?: number | null;
};

export type StraightenConstraint =
  | { vertical_line: { image_idx: number; point_a: [number, number]; point_b: [number, number] } }
  | {
      horizontal_line: { image_idx: number; point_a: [number, number]; point_b: [number, number] };
    };

export type EditorStateV1 = {
  global_yaw_deg: number;
  global_pitch_deg: number;
  global_roll_deg: number;
  view_offset_u?: number | null;
  view_offset_v?: number | null;
  projection: string;
  projection_settings?: ProjectionSettingsV1;
  crop_rect?: CropRect | null;
  output_width: number;
  output_height: number;
  rectilinear_hfov_deg?: number | null;
};

export type AnnotationSpaceV1 = "output_uv";

export type RectF32V1 = { x: number; y: number; width: number; height: number };

export type AnnotationGeometryV1 =
  | { type: "marker"; space: AnnotationSpaceV1; anchor: [number, number] }
  | { type: "note"; space: AnnotationSpaceV1; anchor: [number, number]; text: string }
  | { type: "rect"; space: AnnotationSpaceV1; rect: RectF32V1 }
  | { type: "polyline"; space: AnnotationSpaceV1; points: [number, number][]; closed?: boolean };

export type AnnotationStyleV1 = {
  stroke_px?: number;
  color_rgba?: [number, number, number, number];
  fill_rgba?: [number, number, number, number] | null;
};

export type AnnotationV1 = {
  id: string;
  label?: string;
  geometry: AnnotationGeometryV1;
  style?: AnnotationStyleV1;
};

export type AnnotationLayerV1 = {
  id: string;
  name?: string;
  visible?: boolean;
  locked?: boolean;
  annotations: AnnotationV1[];
};

export type AnnotationDocumentV1 = {
  version: number;
  layers: AnnotationLayerV1[];
  deleted_annotation_ids?: string[];
  deleted_layer_ids?: string[];
};

export type EditorUiV1 = {
  overlays: {
    grid_enabled: boolean;
    grid_density: number;
    horizon_enabled: boolean;
    seam_overlay_enabled: boolean;
    seam_overlay_mode: string;
    mask_overlay_enabled: boolean;
    exposure_overlay_enabled: boolean;
    exposure_overlay_mode: string;
    ghost_overlay_enabled: boolean;
    cost_overlay_enabled: boolean;
    parallax_overlay_enabled?: boolean;
    parallax_overlay_mode?: string;
  };
  detail_viewer: {
    mode: "zoom" | "perspective";
    zoom: number;
    source_image_id: number | null;
  };
  post_process?: {
    preview_mode?: "display_referred" | "true_hdr";
  };
  annotations?: AnnotationDocumentV1;
};

export type PhotometricSettingsV1 = {
  exposure_comp: string;
  exposure_mode: string;
  seam: string;
  seam_mode: string;
  deghost?: "off" | "on" | "auto";
  mask_behavior: string;
  seam_priority_weight: number;
  seam_smoothness_weight: number;
  seam_levels: number;
  blend: string;
  multiband_levels?: number | null;
  /** Graph-cut seam refinement band (0 = off); matches --seam-mincut-band. */
  seam_mincut_band?: number;
  /** Bend neighbouring frames toward each other along seams with a step; absent = off. */
  seam_align?: boolean;
  /** Take up brightness and color differences along seams; absent = off. */
  seam_level?: boolean;
  /** Log2 scale of the finest seam solve. */
  seam_precision?: number;
  /** Blend weight softening radius in px (0 = off); matches --feather-radius. */
  feather_radius?: number;
  /** Mertens exposure-fusion blending; matches --exposure-fusion. */
  exposure_fusion?: boolean;
  /** Auto-enable exposure fusion on high-DR inputs when exposure_fusion is false (ADR-0012); default true. */
  exposure_fusion_auto?: boolean;
  /**
   * Fusion-single modifier (`exposurefusesinglebrackets`): fuse each
   * single exposure with artificial +/-1 EV copies (0/-1/+1 EV) during
   * exposure fusion to recover shadow/highlight detail. Requires
   * exposure_fusion; inert on bracketed projects. Default false.
   */
  exposure_fusion_single?: boolean;
  /**
   * Exposure-fusion well-exposedness sigma (`sigma`, UI default
   * 0.2): width of the Mertens well-exposedness Gaussian. Low sigma = only
   * the best-exposed pixels dominate; higher = more gradual merge, slightly
   * lower contrast. Absent = engine default (0.2, byte-identical legacy).
   */
  exposure_fusion_sigma?: number;
  /** Exposure-fusion algorithm selector; only "default" (the historical path) exists today. */
  exposure_fusion_algorithm?: "default";
  wb_kelvin: number;
  wb_tint: number;
  zero_overlap: boolean;
  exposure_reference_id?: number | null;
  /** Per-image photometric exclusions: ids held out of the exposure solve. */
  excluded_images?: number[] | null;
  vignetting_strength?: number;
  hdr_workflow?: "none" | "merge_to_hdr" | "exposure_fusion";
  /** Opt-in motion rejection for registered RAW HDR brackets (default off). */
  hdr_raw_motion_rejection?: boolean;
  /**
   * "Merge the exposure planes using:". Absent
   * (the serialized-skip default) keeps HDR blend planes as output-only
   * artifacts; a mode makes the Create flow merge the planes into the main
   * output. Requires output.hdr_blend_planes and hdr_workflow === "none".
   */
  hdr_merge_using?: "true_hdr" | "exposure_fusion" | null;
  tonemap?: {
    exposure: number;
    contrast: number;
    saturation: number;
    gamma: number;
    /** Core compression-curve operator; matches hdr::ToneMapOperator (snake_case). */
    operator?: "classic" | "extended_reinhard" | "filmic_hable";
    /** White-point shoulder for extended_reinhard (0.1-100); other operators ignore it. */
    white_point?: number;
  };
  /**
   * RAW/DNG decode preprocessing (ADR-0013); matches core::raw::RawPreprocessParams.
   * The `noise_reduction`/`ca_removal` bools predate the strength/mode upgrade
   * and only carry the legacy semantics: the explicit strength/mode fields take
   * precedence when set to anything but their `Legacy` defaults.
   */
  raw_preprocess?: {
    noise_reduction: boolean;
    ca_removal: boolean;
    /** Serde default "Legacy": fixed 3x3 median governed by noise_reduction; levels select the edge-aware bilateral filter. */
    noise_reduction_strength?: "Legacy" | "Off" | "Low" | "Medium" | "High";
    /** Serde default "LegacyFixed": fixed radial scales governed by ca_removal. */
    ca_mode?: "LegacyFixed" | "Adaptive" | "Manual";
    /** Manual radial-scale offsets added to 1.0 (legacy fixed = +0.0005 / -0.0005). */
    ca_manual_scales?: { r: number; b: number };
    /** Reconstruct clipped highlights before demosaic; serde default false. */
    highlight_recovery?: boolean;
  };
};

export type ResponseCurveSelectionV1 = "linear" | "auto" | { explicit: { asset_id: string } };

export type ResponseCurveProvenanceV1 = {
  source_kind?: "manual" | "estimated_bracket_set" | "template_import";
  source_label?: string | null;
  tool_version?: string;
  content_hash?: string;
};

export type ResponseCurveChannelsV1 =
  | { channels: "mono"; samples: number[] }
  | { channels: "rgb"; red: number[]; green: number[]; blue: number[] };

export type ResponseCurveAssetV1 = {
  version: number;
  id: string;
  name: string;
  camera_model_key?: string | null;
  channels: ResponseCurveChannelsV1;
  provenance?: ResponseCurveProvenanceV1;
};

export type ResponseCurveQualityMetricsV1 = {
  coverage: number;
  residual_mean: number;
  residual_p95: number;
  sample_count: number;
  warnings: string[];
};

export type ResponseCurveEstimateV1 = {
  asset: ResponseCurveAssetV1;
  metrics: ResponseCurveQualityMetricsV1;
};

export type ResponseCurveEstimateResponse = {
  bracket_id: string;
  image_ids: number[];
  estimate: ResponseCurveEstimateV1;
};

export type ColorManagementSettingsV1 = {
  enabled: boolean;
  ocio_config?: string | null;
  display: string;
  view: string;
};

export type OutputSettingsV1 = {
  format: string;
  ldr_profile?: string | null;
  hdr_profile?: string | null;
  colorspace: string;
  input_assume: string;
  stereo_layout?: string;
  /** "Exposure planes"; absent when off (skip-at-default). */
  blend_planes?: boolean;
  /**
   * "HDR exposure planes": same
   * `<stem>_exposure_<n>.tif` names as blend_planes but scene-linear 32-bit
   * float radiance. Mutually exclusive with blend_planes (same files, one
   * format); absent when off (skip-at-default).
   */
  hdr_blend_planes?: boolean;
};

export type RollingShutterScanDirectionV1 = "top_to_bottom" | "bottom_to_top";

export type RollingShutterParamsV1 = {
  enabled: boolean;
  scan_direction: RollingShutterScanDirectionV1;
  yaw_rad: number;
  pitch_rad: number;
  roll_rad: number;
};

/** Optimizer ▸ per-image Viewpoint (Reset / Keep / Optimize). */
export type ImageViewpointMode = "reset" | "keep" | "optimize";

export type ProjectOptimizeV1 = {
  lens_grouping: string;
  focal_bin_mm: number;
  optimize_poses: boolean;
  fixed_images: number[];
  optimize_lens: boolean;
  optimize_distortion: boolean;
  optimize_principal_point: boolean;
  optimize_shift: boolean;
  optimize_viewpoint: boolean;
  viewpoint_plane_axis: string;
  robust_loss: string;
  self_calib: string;
  self_calib_iters: number;
  optimize_rolling_shutter: boolean;
  rolling_shutter_default?: RollingShutterParamsV1 | null;
  vignetting: string;
  vignetting_terms: number;
  vignetting_lambda: number;
  ca: string;
  ca_model: string;
  /** Image ids held fixed in the solve (Optimizer panel
   * "Optimize per image" / "Use control points of"). Unset = all optimized. */
  excluded_images?: number[] | null;
  /** "Level in second pass" — level the horizon from
   * the hor/vert line constraints after the main solve. Unset = off. */
  level_second_pass?: boolean;
  /** Optimizer ▸ per-image Viewpoint: image id (JSON string key) →
   * mode. Unset/missing entries = "optimize" (historical behavior). */
  viewpoint_modes?: Record<string, ImageViewpointMode> | null;
};

export type PlaneAxis = "x" | "y" | "z";

export type ParallaxRegionPolygonV1 = {
  polygon_uv: [number, number][];
};

export type ParallaxPlaneV1 = {
  axis: PlaneAxis;
  priority?: number;
  regions?: ParallaxRegionPolygonV1[];
};

export type DepthHintSettingsV1 = {
  enabled: boolean;
  res_scale?: number;
  conf_min?: number;
  max_images?: number;
};

export type ParallaxSeamSettingsV1 = {
  parallax_smoothness_weight?: number;
};

export type ParallaxSettingsV1 = {
  mode: string;
  planes: ParallaxPlaneV1[];
  depth_hints: DepthHintSettingsV1;
  seam: ParallaxSeamSettingsV1;
};

export type RigSlotV1 = {
  id: string;
  label: string;
  rotation_rig_from_cam: number[][];
  translation_rig?: [number, number, number] | null;
  lock_rotation: boolean;
  lock_translation: boolean;
};

export type RigInstanceV1 = {
  id: string;
  slots: Record<string, number>;
};

export type ProjectRigV1 = {
  version: number;
  name: string;
  slots: RigSlotV1[];
  instances: RigInstanceV1[];
};

export type StereoConvergenceV1 = {
  mode: string;
  distance_m?: number | null;
  yaw_offset_deg?: number | null;
};

export type StereoSettingsV1 = {
  enabled: boolean;
  baseline_m: number;
  left_slot_id: string;
  right_slot_id: string;
  convergence: StereoConvergenceV1;
  lock_seams_across_eyes: boolean;
};

export type PatchSource =
  | { type: "image"; image_id: number; viewpoint_correction: boolean }
  | { type: "clone"; source_yaw_deg: number; source_pitch_deg: number };

export type Patch = {
  id: string;
  name: string;
  enabled: boolean;
  region: CropRect;
  mask?: unknown | null;
  source: PatchSource;
  opacity: number;
  feather: number;
  priority: number;
};

export type StitchMode = "panorama" | "planar_mosaic";
export type PlanarTransformModel = "affine" | "homography";

export type PlanarMosaicSettingsV1 = {
  transform_model: PlanarTransformModel;
  reference_image_id?: number | null;
};

export type ExclusionRectV1 = { x: number; y: number; w: number; h: number };

export type ControlPointAssistantSettingsV1 = {
  exclude_from_mask_red: boolean;
  mask_red_threshold: number;
  exclusion_rects: Record<number, ExclusionRectV1[]>;
  missing_pairs_cap: number;
  sensitivity_preset: string;
  generator_plugin?: string | null;
};

export type AssistantHintV1 =
  | "low_overlap"
  | "low_texture_or_blur"
  | "likely_parallax"
  | "exposure_or_content_mismatch"
  | "unknown";

export type MissingPairV1 = {
  image_i: number;
  image_j: number;
  hint: AssistantHintV1;
  reason: string;
  num_keypoints_i: number;
  num_keypoints_j: number;
  num_raw_matches: number;
  num_inliers: number;
  inlier_ratio: number;
  mean_residual_px: number;
};

export type ControlPointAssistantReportV1 = {
  version: number;
  total_pairs_considered: number;
  missing_pairs_cap: number;
  missing_pairs: MissingPairV1[];
};

/** What `editor_auto_crop` keeps: everything covered, or no empty edges. */
export type EditorCropFit = "all" | "clean";

/** What `editor_reframe` sets back to the automatic framing. */
export type EditorFramePart = "projection" | "horizon" | "crop";

/** Sidecar of `seam_spot_candidates`, which `appPreviewImages` fetches: the
 * photos that show the spot, best first, with one of its `urls` each, and the
 * one the seams use there (null when the seams are not solved). */
export type SeamSpotCandidates = {
  current: number | null;
  image_ids: number[];
};
