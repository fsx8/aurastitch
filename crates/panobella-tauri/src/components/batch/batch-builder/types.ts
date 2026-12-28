import type { I18nVars } from "../../../i18n";
export type GroupingConfigV1 = {
  version: number;
  mode: string;
  pano_gap_seconds: number;
  clock_drift_seconds: number;
  naive_time_zone: string;
  min_images: number;
  anchor_slot?: string | null;
  filename_prefix_delimiters: string;
  bracket_size_override?: number | null;
  bracket_span_seconds: number;
};

export type GroupingManifestGroupV1 = {
  id: string;
  name?: string | null;
  capture_time?: string | null;
  slots: Record<string, string[]>;
  brackets?: Array<{ id: string; images: string[] }>;
};

export type GroupingManifestV1 = {
  version: number;
  config: GroupingConfigV1;
  groups: GroupingManifestGroupV1[];
  unassigned: Array<{ path: string; reason: string }>;
  warnings: string[];
};

export type GroupingDiagnosticsV1 = {
  version: number;
  events: Array<{
    kind: string;
    group_id?: string | null;
    image?: string | null;
    slot?: string | null;
    message: string;
  }>;
};

export type BuilderJob = {
  group_id: string;
  name_hint: string;
  inputs_abs: string[];
  bracket_ids_by_rel: Record<string, string>;
};

export type BuilderPlan = {
  input_dir: string;
  pattern: string;
  recursive: boolean;
  manifest: GroupingManifestV1;
  diagnostics: GroupingDiagnosticsV1;
  jobs: BuilderJob[];
};

export type CreateResp = {
  version: number;
  state_path: string;
  output_dir: string;
  jobs: number;
  summary_path: string;
};

export type GroupingPreset = {
  name: string;
  config: GroupingConfigV1;
};

export type TrFn = (key: string, vars?: I18nVars) => string;
