import type {
  ColorManagementSettingsV1,
  ControlPointAssistantSettingsV1,
  EditorStateV1,
  EditorUiV1,
  OutputSettingsV1,
  ParallaxSettingsV1,
  Patch,
  PhotometricSettingsV1,
  PlanarMosaicSettingsV1,
  ProjectOptimizeV1,
  ProjectRigV1,
  ResponseCurveAssetV1,
  ResponseCurveSelectionV1,
  StereoSettingsV1,
  StraightenConstraint,
  StitchMode,
} from "./editor";
import type {
  LensDbProjectDecisionV1,
  LensGroupV1,
  LensProfileBindingV1,
  LensProfileV1,
} from "./lens";
import type {
  CameraMetadataOverrideV1,
  ExifSummaryV1,
  MetadataPlacementSettingsV1,
  ProjectMetadataV1,
} from "./metadata";
import type { PreferencesV1 } from "./preferences";

export type RecoveryPointResponse = {
  kind: "backup" | "autosave";
  snapshot_path: string;
  created_at: string | null;
  bytes: number;
  changed_fields: string[];
  diff_vs_current: string[];
};

export type CacheStatsResponse = {
  cache_dir: string;
  total_bytes: number;
  bytes_by_namespace: Record<string, number>;
};

export type CacheRepairResponse = {
  report: { corrupt?: unknown[]; missing_meta?: number };
  recomputed_preview: boolean;
};

export type ProjectImageV1 = {
  id: number;
  image: { path: string };
  exif?: ExifSummaryV1 | null;
  source_metadata?: ExifSummaryV1 | null;
  camera_metadata_override?: CameraMetadataOverrideV1 | null;
  lens_group_id?: string | null;
  exposure_group_id?: string | null;
  wb_group_id?: string | null;
  wb_kelvin_offset: number;
  wb_tint_offset: number;
  enabled: boolean;
  viewpoint_correction: boolean;
  /**
   * Per-image Blend Priority (default 100 = neutral): relative crossfade share
   * weight, consulted only while optimum seam finding is off. Absent on older
   * projects = 100.
   */
  blend_priority?: number;
  bracket_id?: string | null;
  exposure_value?: number | null;
  exposure_gain_rgb?: [number, number, number] | null;
  /** Why the alignment left this photo out; cleared by including or leaving it out. */
  unplaced?: UnplacedReason | null;
};

export type UnplacedReason = "no_overlap" | "few_points" | "blurred";

/**
 * Solved per-image pose (Rust `CameraPose`): row-major rotation matrix plus
 * the calibration fields pose editing must never touch (ADR-0006).
 */
export type CameraPoseV1 = {
  rotation: [[number, number, number], [number, number, number], [number, number, number]];
  focal_length_px: number;
  lens?: unknown | null;
  ca?: unknown | null;
  translation?: [number, number, number] | null;
};

export type ControlPointV1 = {
  id?: string | null;
  image_i: number;
  image_j: number;
  point_i: [number, number];
  point_j: [number, number];
  enabled?: boolean | null;
  weight?: number | null;
};

export type ControlPoint2DV1 = {
  id: string;
  image: number | string;
  x: number;
  y: number;
  linked_to?: string | null;
  enabled?: boolean | null;
  weight?: number | null;
};

export type ControlPointsV1 = {
  version: 1;
  points: ControlPointV1[];
};

export type ControlPointsV2 = {
  version: 2;
  points: ControlPoint2DV1[];
};

export type ProjectControlPoints = ControlPointsV1 | ControlPointsV2;

/** One row of the `cp_list` response. */
export type CpListEntry = {
  /** Position in `project.control_points.points` — the `cp_delete` key. */
  index: number;
  image_i: number;
  image_j: number;
  point_i: [number, number];
  point_j: [number, number];
  enabled: boolean;
  weight: number;
  /** Always "normal" today (line CPs ship disabled). */
  kind: string;
  /** Per-CP residual in px, recomputed on demand; null = em-dash. */
  error_px: number | null;
};

export type CpListResponse = {
  points: CpListEntry[];
  /** False when no usable solution is stored: distances render em-dash. */
  solution_available: boolean;
};

export type PanobellaProjectV1 = {
  version: number;
  stitch_mode: StitchMode;
  planar: PlanarMosaicSettingsV1;
  images: ProjectImageV1[];
  lens_groups: LensGroupV1[];
  lens_group_camera_overrides?: Record<string, CameraMetadataOverrideV1 | null>;
  lens_db_decisions?: Record<string, LensDbProjectDecisionV1>;
  lens_profiles?: LensProfileV1[];
  lens_profile_bindings?: Record<string, LensProfileBindingV1 | undefined>;
  response_curves?: ResponseCurveAssetV1[];
  lens_group_response_curves?: Record<string, ResponseCurveSelectionV1>;
  image_response_curves?: Record<string, ResponseCurveSelectionV1>;
  optimize?: ProjectOptimizeV1 | null;
  control_points?: ProjectControlPoints | null;
  masks?: Record<string, { path: string } | undefined>;
  /** Solved camera poses persisted by the align step (CLI align + desktop align job). */
  camera_solution?: {
    version: number;
    poses: Record<string, CameraPoseV1>;
    inputs_hash: string;
    mean_reprojection_error_px: number;
    solver: string;
  } | null;
  rig?: ProjectRigV1 | null;
  stereo?: StereoSettingsV1 | null;
  photometric: PhotometricSettingsV1;
  output?: OutputSettingsV1;
  color_management?: ColorManagementSettingsV1;
  metadata?: ProjectMetadataV1;
  metadata_placement?: MetadataPlacementSettingsV1;
  editor: EditorStateV1;
  parallax: ParallaxSettingsV1;
  editor_ui: EditorUiV1;
  patches: Patch[];
  control_point_assistant: ControlPointAssistantSettingsV1;
  straighten_constraints?: StraightenConstraint[] | null;
  /** Paint-based hard seam constraints (ADR-0032/E2): canvas-pinned
   * ownership raster in a content-addressed sidecar PNG under assets/. */
  seam_constraints?: {
    canvas_width: number;
    canvas_height: number;
    layer: {
      path: string;
      content_hash?: string | null;
      width?: number | null;
      height?: number | null;
    };
  } | null;
};

export type UndoStateResponse = {
  can_undo: boolean;
  can_redo: boolean;
  undo_len: number;
  redo_len: number;
};

export type OpenTargetKind = "none" | "project" | "viewer" | "batch_list" | "unsupported";

export type RecentFileEntry = {
  path: string;
  kind: OpenTargetKind;
};

export type BatchListSummaryResponse = {
  path: string;
  total_jobs: number;
  pending_jobs: number;
  running_jobs: number;
  done_jobs: number;
  failed_jobs: number;
  recovery_note: string | null;
};

export type BatchListJobResponse = {
  id: string;
  name?: string;
  project_path: string;
  output_dir: string;
  status: "pending" | "running" | "done" | "failed";
  attempts: number;
  last_error: string | null;
  last_error_code?: string | null;
  started_at: string | null;
  finished_at: string | null;
};

export type BatchListDetailResponse = BatchListSummaryResponse & {
  jobs: BatchListJobResponse[];
};

export type GpuDeviceInfo = {
  id: string;
  name: string;
  backend: string;
  device_type: string;
  vendor: number;
  device: number;
};

/** One non-warp stage entry of the last render's GPU diagnostics (Rust
 * `GpuStageSnapshot` in `src-tauri/src/services/pipeline.rs`): the run
 * report's `GpuStageReport` (ADR-0029 telemetry + the ADR-0031 fused slot)
 * projected down to the fields the diagnostics readout consumes. */
export type GpuRenderStageDiagnostics = {
  /** Stage name as the backend emits it; the fused tonemap+encode+dither
   * kernel is its own stage (`fused`, ADR-0031). */
  stage: "blend" | "fill" | "tonemap" | "dither" | "fused";
  used: boolean;
  fallback_reason: string | null;
};

/** Last completed desktop render's GPU-path observation
 * (`settings_get_gpu_render_diagnostics`; mirrors the backend snapshot).
 * `stages` carries the snapshot's non-warp stage observations in stage
 * order (blend, fill, tonemap, dither, fused; ADR-0029 + ADR-0031) — an
 * entry appears only when the render's run report recorded the stage, so
 * an empty array means "no GPU stage story" (GPU off, or a report that
 * predates the fields). */
export type GpuRenderDiagnostics = {
  requested: boolean;
  used: boolean;
  supported: boolean | null;
  fallback_reason: string | null;
  selected_device_id: string | null;
  selected_device_name: string | null;
  selected_backend: string | null;
  stages: GpuRenderStageDiagnostics[];
  recorded_at: string;
};

export type OpenPathPlanResponse = {
  image_paths: string[];
  project_paths: string[];
  viewer_paths: string[];
  batch_lists: BatchListSummaryResponse[];
  unsupported_paths: string[];
  errors: string[];
};

export type LaunchContextResponse = {
  kind: OpenTargetKind;
  path: string | null;
  message: string | null;
  restored_session: boolean;
};

export type ProjectStateResponse = {
  project_path: string | null;
  autosave_path: string | null;
  recovery_available: boolean;
  /** The config-dir autosave of the last untitled session
   * exists while a saved project is open — a crash left unsaved work the
   * boot restore skipped. Offer "Restore autosave" with `which: "untitled"`. */
  untitled_autosave_available?: boolean;
  dirty: boolean;
  undo: UndoStateResponse;
  project: PanobellaProjectV1;
  editor_preview_mode: "display_referred" | "true_hdr";
  recent_projects: string[];
  recent_files: RecentFileEntry[];
  session_restore_enabled: boolean;
  preferences: PreferencesV1;
  preferences_sources?: Record<string, "default" | "managed" | "user">;
  managed_defaults_path?: string | null;
  managed_defaults_warnings?: string[];
  /** Stale-solution warning: stored solution no longer matches its
   * alignment inputs. Backend-computed; absent in older responses. */
  solution_stale?: boolean;
};

export type AppendProjectResponse = {
  report: unknown;
  state: ProjectStateResponse;
};

export type CalibrationSaveProfileResponse = {
  state: ProjectStateResponse;
  profile_id: string;
};
