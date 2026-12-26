import type { ProjectStateResponse } from "./project";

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
export type JobEventPayload = { job: JobSummary; log?: JobLogLine | null };

/**
 * The shell-level PlanarMosaic suggestion:
 * raised from an align job whose structured result flagged the pipeline's
 * poor rotation-only-solve warning. Dismissal persists per solve-error
 * fingerprint through the shared `warning_acknowledgements` preference
 * (see usePlanarSuggestion).
 */
export type PlanarSuggestion = { meanErrorPx: number | null };

export type RecipeSummary = {
  id: string;
  name: string;
  description?: string | null;
  app_version_min: string;
  explanation_md: string;
};

export type ApplyRecipeResponse = {
  recipe_id: string;
  changed: string[];
  state: ProjectStateResponse;
};
