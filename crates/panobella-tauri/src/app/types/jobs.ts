import type { ProjectStateResponse, UnplacedReason } from "./project";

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
/** A photo an alignment could not connect and left out (`job_start_align`). */
export type UnplacedPhoto = {
  image_id: number;
  reason: UnplacedReason;
  /** The photo it shares the most points with, and how many. */
  best_pair: number | null;
  points: number;
};
/** The parts of an align job's `result_json` the window reads. */
export type AlignJobResult = {
  preview_path: string;
  suggest_planar_mosaic: boolean;
  mean_reprojection_error_px: number | null;
  unplaced: UnplacedPhoto[];
};
/** `result_json` of `job_start_closer_search`. */
export type CloserSearchResult = {
  connected: boolean;
  /** Points found, shared with the photo `best_pair`. */
  points: number;
  best_pair: number | null;
  mean_reprojection_error_px: number | null;
};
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
