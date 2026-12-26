import React from "react";
import { parseJobResult } from "../../components/job-center/parse";
import { useTr } from "../../i18n";
import { appInvoke } from "../../runtime";
import { JOB_KINDS } from "../jobKinds";
import { normalizePreferences } from "../preferences";
import { useAppStore, useAppStoreApi } from "../store";
import type {
  JobDetail,
  JobSummary,
  PlanarSuggestion,
  PreferencesV1,
  ProjectStateResponse,
} from "../types";
import { useWarningAck } from "./useWarningAck";

type UsePlanarSuggestionArgs = {
  prefsDraft: PreferencesV1 | null;
  projectState: ProjectStateResponse | null;
  setPrefsDraft: (value: PreferencesV1) => void;
  setProjectState: (
    updater: (prev: ProjectStateResponse | null) => ProjectStateResponse | null,
  ) => void;
  setError: (message: string | null) => void;
};

/** Dismissal persists through the shared warning-acknowledgement preference,
 * fingerprinted with the solve's mean error so a *different* poor solve asks
 * again (the same error stays dismissed across restarts). Global scope, like
 * every `warning_acknowledgements` entry. */
export const PLANAR_SUGGESTION_WARNING_ID = "planar_mosaic_suggestion";

function suggestionFingerprint(suggestion: PlanarSuggestion): string {
  return suggestion.meanErrorPx != null ? `px:${suggestion.meanErrorPx.toFixed(2)}` : "px:unknown";
}

/**
 * PlanarMosaic suggestion: when an align job
 * lands a poor rotation-only solve, the backend run report carries the
 * pipeline warning and the job result surfaces it as a structured
 * `suggest_planar_mosaic` flag. This hook watches the job list for finished
 * align jobs, pulls their result, and raises a dismissible banner offering
 * the switch to PlanarMosaic — never auto-switching (detection is
 * heuristic).
 *
 * The trigger consumes the store's `jobs` array rather than the job event
 * stream: the browser-mock has no event source (the progress dialog's poll
 * feeds the same store), so one code path serves both backends.
 */
export function usePlanarSuggestion(args: UsePlanarSuggestionArgs) {
  const jobs = useAppStore((store) => store.jobs);
  const planarSuggestion = useAppStore((store) => store.planarSuggestion);
  const setPlanarSuggestion = useAppStore((store) => store.setPlanarSuggestion);
  const storeApi = useAppStoreApi();
  const tr = useTr();

  const { prefsDraft, projectState } = args;

  const { acknowledge } = useWarningAck(PLANAR_SUGGESTION_WARNING_ID, args);

  /** Boot-snapshot jobs (past timestamps) must not raise the banner. */
  const mountTimeRef = React.useRef<number | null>(null);
  React.useEffect(() => {
    if (mountTimeRef.current === null) mountTimeRef.current = Date.now();
  }, []);

  /** Align jobs whose result this hook already inspected. */
  const inspectedRef = React.useRef<Set<string>>(new Set());

  React.useEffect(() => {
    const mountMs = mountTimeRef.current ?? Number.MAX_SAFE_INTEGER;
    const finished = (job: JobSummary) => {
      const finishedMs = Date.parse(job.finished_at ?? "");
      return Number.isFinite(finishedMs) && finishedMs >= mountMs;
    };
    const pending = jobs.filter(
      (job) =>
        job.kind === JOB_KINDS.alignImages &&
        job.status === "succeeded" &&
        finished(job) &&
        !inspectedRef.current.has(job.id),
    );
    for (const job of pending) {
      inspectedRef.current.add(job.id);
      appInvoke<JobDetail>("job_get", { job_id: job.id })
        .then((detail) => {
          const parsed = parseJobResult(detail?.result_json ?? null);
          if (!parsed?.suggestPlanarMosaic) return;
          setPlanarSuggestion({ meanErrorPx: parsed.meanReprojectionErrorPx });
        })
        .catch(() => {
          /* best-effort: a vanished job record must not break the shell */
        });
    }
  }, [jobs, setPlanarSuggestion]);

  const storedAck = React.useMemo(() => {
    const effective = normalizePreferences(prefsDraft ?? projectState?.preferences);
    return effective.warning_acknowledgements[PLANAR_SUGGESTION_WARNING_ID] ?? null;
  }, [prefsDraft, projectState?.preferences]);

  const fingerprint = planarSuggestion ? suggestionFingerprint(planarSuggestion) : null;
  /** Same fingerprint stays dismissed (incl. across restarts); a different
   * poor solve re-raises the banner. */
  const visible = planarSuggestion != null && fingerprint != null && storedAck !== fingerprint;

  const dismiss = React.useCallback(() => {
    if (planarSuggestion) void acknowledge(suggestionFingerprint(planarSuggestion));
  }, [acknowledge, planarSuggestion]);

  /** Switch the session project to PlanarMosaic (the suggestion's offered
   * action; explicit user intent, never automatic). */
  const switchToPlanarMosaic = React.useCallback(async () => {
    try {
      const nextState = await appInvoke<ProjectStateResponse>("project_set_stitch_mode", {
        stitch_mode: "planar_mosaic",
      });
      storeApi.getState().applyProjectState(nextState);
      // The suggestion is resolved: keep it from re-raising for this solve.
      dismiss();
    } catch (error: unknown) {
      storeApi.getState().setError(String(error));
    }
  }, [dismiss, storeApi]);

  const px = planarSuggestion?.meanErrorPx;
  const bannerMessage =
    px != null
      ? tr(
          "The rotation-only alignment converged to {px}px mean error, which fits this set poorly. If these are scanned documents, a planar mosaic, or the camera moved between shots, PlanarMosaic mode may fit better.",
          { px: px.toFixed(1) },
        )
      : tr(
          "The rotation-only alignment fits this set poorly. If these are scanned documents, a planar mosaic, or the camera moved between shots, PlanarMosaic mode may fit better.",
        );

  return {
    /** Non-null while a suggestion banner should render. */
    suggestion: visible ? planarSuggestion : null,
    bannerMessage,
    dismiss,
    switchToPlanarMosaic,
  };
}
