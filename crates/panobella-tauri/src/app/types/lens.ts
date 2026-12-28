export type LensDbMatchQueryV1 = {
  camera_make?: string | null;
  camera_model?: string | null;
  lens_model?: string | null;
  focal_length_mm?: number | null;
  orientation?: number | null;
  focus_distance_m?: number | null;
};

export type LensDbMatchScoreV1 = {
  total_score: number;
  camera_score: number;
  lens_score: number;
  focal_length_score: number;
  orientation_score: number;
  focus_score: number;
  focal_length_delta_mm?: number | null;
  reasons: string[];
};

export type LensDbMatchCandidateV1 = {
  entry_stable_id: string;
  variant_stable_id: string;
  entry_payload_hash: string;
  variant_payload_hash: string;
  score: LensDbMatchScoreV1;
  query: LensDbMatchQueryV1;
};

export type LensDbResolvedMatchV1 = {
  candidate: LensDbMatchCandidateV1;
  alternatives: LensDbMatchCandidateV1[];
};

export type LensDbAmbiguousMatchV1 = {
  query: LensDbMatchQueryV1;
  candidates: LensDbMatchCandidateV1[];
  guidance: string[];
};

export type LensDbNoMatchV1 = {
  query: LensDbMatchQueryV1;
  reason: string;
  guidance: string[];
};

export type LensDbAutoMatchOutcomeV1 =
  | { status: "matched"; candidate: LensDbMatchCandidateV1; alternatives: LensDbMatchCandidateV1[] }
  | {
      status: "ambiguous";
      query: LensDbMatchQueryV1;
      candidates: LensDbMatchCandidateV1[];
      guidance: string[];
    }
  | { status: "no_match"; query: LensDbMatchQueryV1; reason: string; guidance: string[] };

export type LensDbProjectDecisionV1 =
  | { status: "matched"; candidate: LensDbMatchCandidateV1; alternatives: LensDbMatchCandidateV1[] }
  | { status: "no_match"; query: LensDbMatchQueryV1; reason: string; guidance: string[] };

export type LensDbVariantKeyV1 = {
  focal_length_mm?: number | null;
  focal_length_tolerance_mm: number;
  orientation?: number | null;
  focus_distance_m?: number | null;
  focus_distance_tolerance_m: number;
};

export type LensDbQualityMetricsV1 = {
  sample_count: number;
  mean_reprojection_error_px?: number | null;
  confidence_score?: number | null;
  recommendation?: string | null;
};

export type LensDbSaveTargetV1 =
  | { mode: "replace_variant"; entry_stable_id: string; variant_stable_id: string }
  | { mode: "create_variant"; entry_stable_id: string; variant_stable_id: string }
  | {
      mode: "create_entry";
      entry_stable_id: string;
      display_name: string;
      camera_make?: string | null;
      camera_model: string;
      lens_model: string;
      lens_aliases: string[];
      variant_stable_id: string;
    };

export type LensDbFieldDiffV1 = {
  field_path: string;
  before?: unknown;
  after?: unknown;
};

export type LensDbCompatibilitySummaryV1 = {
  matching_project_ids: string[];
  matching_lens_group_ids: string[];
  matching_image_ids: number[];
};

export type LensDbSavePreviewV1 = {
  target: LensDbSaveTargetV1;
  diffs: LensDbFieldDiffV1[];
  compatibility: LensDbCompatibilitySummaryV1;
  will_create_backup: boolean;
  backup_id?: string | null;
};

export type LensDbAutoMatchResponse = {
  global_db_path: string;
  query_count: number;
  mixed_queries: boolean;
  outcome: LensDbAutoMatchOutcomeV1;
};

export type LensDbSavePreviewResponse = {
  global_db_path: string;
  preview: LensDbSavePreviewV1;
};

export type LensDbWriteResponse = {
  global_db_path: string;
  backups: number;
};

export type LensModelParamsV1 = {
  fx?: number | null;
  fy?: number | null;
  cx?: number | null;
  cy?: number | null;
  k1?: number | null;
  k2?: number | null;
  k3?: number | null;
  p1?: number | null;
  p2?: number | null;
  /** Present when `kind` is `FisheyeEquidistant` (input lens model). */
  fisheye?: {
    format?: string | null;
    fov_deg?: number | null;
  } | null;
  [key: string]: unknown;
};

export type LensProfileV1 = {
  id: string;
  name?: string | null;
  source?: string | null;
  kind?: string | null;
  params?: LensModelParamsV1 | null;
  locks?: Record<string, unknown> | null;
  priors?: Record<string, unknown> | null;
  rolling_shutter?: Record<string, unknown> | null;
  vignetting?: Record<string, unknown> | null;
  chromatic_aberration?: Record<string, unknown> | null;
  [key: string]: unknown;
};

export type LensGroupV1 = {
  id: string;
  kind?: string | null;
  params?: LensModelParamsV1 | null;
  [key: string]: unknown;
};

export type LensProfileBindingV1 = {
  profile_id: string;
  locked?: boolean;
  applied_payload_hash?: string | null;
  [key: string]: unknown;
};

export type LensProfileStatusV1 = {
  id: string;
  name?: string | null;
  source?: string | null;
  kind?: string | null;
  payload_hash?: string | null;
  [key: string]: unknown;
};

export type LensGroupBindingStatusV1 = {
  profile_id?: string | null;
  locked?: boolean;
  applied_payload_hash?: string | null;
  [key: string]: unknown;
};

export type LensGroupStatusV1 = {
  lens_group_id: string;
  status: "in_sync" | "out_of_sync" | "missing_profile" | string;
  binding?: LensGroupBindingStatusV1 | null;
  profile?: LensProfileStatusV1 | null;
  [key: string]: unknown;
};

export type LensProfilesStatusResponse = {
  lens_groups?: LensGroupStatusV1[];
  profiles?: LensProfileStatusV1[];
};

export type CalibrationSolveResponse = {
  analysis?: {
    recommendation?: { status?: string | null; message?: string | null };
    metrics?: {
      mean_reprojection_error_px?: number | null;
      rms_reprojection_error_px?: number | null;
      coverage?: { min?: number | null; mean?: number | null };
    };
  };
  before_params?: Record<string, number | null | undefined>;
  profile_preview?: {
    id?: string;
    name?: string;
    source?: string | null;
    kind?: string | null;
    params?: LensModelParamsV1 | null;
  } | null;
};
