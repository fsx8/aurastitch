export type JobSummary = {
  id: string;
  kind: string;
  status: "queued" | "running" | "succeeded" | "failed" | "canceled";
  progress: number;
  started_at: string | null;
  finished_at: string | null;
  message: string | null;
};

export type JobLogLine = { ts: string | null; level: string; message: string };
export type JobDetail = { job: JobSummary; logs: JobLogLine[]; result_json: string | null };

export type JobToolVersion = {
  tool_id?: string;
  verified?: boolean;
  pinned_version?: string;
  reported_version?: string;
};

export type JobPluginRun = {
  kind?: string;
  plugin_id?: string;
  deterministic?: boolean;
  non_determinism_reason?: string;
  input_digest_sha256?: string;
  output_digest_sha256?: string;
  tool_versions?: JobToolVersion[];
};

export type HookSource = string | { path?: string };

export type HookArtifacts = {
  version?: number;
  stage?: string | null;
  artifacts_dir?: string | null;
  output_sha256?: string | null;
  events?: string | null;
  preview?: unknown[] | null;
  sources?: HookSource[] | null;
};

export type GpuWarpSampling = {
  used?: boolean;
  selected_device_name?: string | null;
  selected_backend?: string | null;
  selected_device_id?: string | null;
  fallback_reason?: string | null;
};

export type PostProcessSummary = {
  hdr_workflow?: string;
  hdr_exposure_ev?: number | null;
  tone_curve_strength?: number | null;
  saturation?: number | null;
};

export type RunReport = {
  gpu?: {
    warp_sampling?: GpuWarpSampling | null;
  };
  timings_ms?: {
    stages?: Record<string, number> | null;
  };
  pipeline?: unknown;
  post_process?: PostProcessSummary | null;
  plugin_runs?: JobPluginRun[] | null;
};

export type RawJobResult = {
  output_path?: string;
  run_report_json?: string;
  hooks?: HookArtifacts | null;
  stage?: string | null;
  out_dir?: string | null;
  events?: string | null;
  preview?: unknown[] | null;
  /** Align jobs: the pipeline flagged a poor rotation-only solve (the
   * PlanarMosaic run-report warning) — the shell offers the switch. */
  suggest_planar_mosaic?: boolean;
  mean_reprojection_error_px?: number | null;
};

export type ParsedJobResult = {
  outputPath: string | null;
  runReportJsonText: string | null;
  gpu: GpuWarpSampling | null;
  timingsStages: Record<string, number> | null;
  pipeline: unknown;
  postProcess: PostProcessSummary | null;
  pluginRuns: JobPluginRun[] | null;
  hooks: HookArtifacts | null;
  suggestPlanarMosaic: boolean;
  meanReprojectionErrorPx: number | null;
};

export type ExternalToolsConfigResponse = {
  data?: {
    editors?: Array<{ id?: string; name?: string | null }>;
  };
};

export type TrFn = (
  s: string,
  vars?: Record<string, string | number | boolean | null | undefined>,
) => string;
