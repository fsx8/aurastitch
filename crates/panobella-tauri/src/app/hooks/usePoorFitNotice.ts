import React from "react";
import { parseJobResult } from "../../components/job-center/parse";
import { useTr } from "../../i18n";
import { appInvoke } from "../../runtime";
import { JOB_KINDS } from "../jobKinds";
import { normalizePreferences } from "../preferences";
import { useAppStore } from "../store";
import type {
  JobDetail,
  JobSummary,
  PoorFitNotice,
  PreferencesV1,
  ProjectStateResponse,
} from "../types";
import { useWarningAck } from "./useWarningAck";

type UsePoorFitNoticeArgs = {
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
export const POOR_FIT_WARNING_ID = "poor_alignment_fit";

function noticeFingerprint(notice: PoorFitNotice): string {
  return notice.meanErrorPx != null ? `px:${notice.meanErrorPx.toFixed(2)}` : "px:unknown";
}

/**
 * When an align job lands a poor solve, the backend run report carries the
 * pipeline warning and the job result surfaces it as a structured `poor_fit`
 * flag. This hook watches the job list for finished align jobs, pulls their
 * result, and raises a dismissible notice that says how far off the points
 * are. It offers no other stitch mode: a high error alone is no evidence that
 * the scene is flat.
 *
 * The trigger consumes the store's `jobs` array rather than the job event
 * stream: the browser-mock has no event source (the progress dialog's poll
 * feeds the same store), so one code path serves both backends.
 */
export function usePoorFitNotice(args: UsePoorFitNoticeArgs) {
  const jobs = useAppStore((store) => store.jobs);
  const poorFitNotice = useAppStore((store) => store.poorFitNotice);
  const setPoorFitNotice = useAppStore((store) => store.setPoorFitNotice);
  const tr = useTr();

  const { prefsDraft, projectState } = args;

  const { acknowledge } = useWarningAck(POOR_FIT_WARNING_ID, args);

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
          if (!parsed?.poorFit) return;
          setPoorFitNotice({ meanErrorPx: parsed.meanReprojectionErrorPx });
        })
        .catch(() => {
          /* best-effort: a vanished job record must not break the shell */
        });
    }
  }, [jobs, setPoorFitNotice]);

  const storedAck = React.useMemo(() => {
    const effective = normalizePreferences(prefsDraft ?? projectState?.preferences);
    return effective.warning_acknowledgements[POOR_FIT_WARNING_ID] ?? null;
  }, [prefsDraft, projectState?.preferences]);

  const fingerprint = poorFitNotice ? noticeFingerprint(poorFitNotice) : null;
  /** Same fingerprint stays dismissed (incl. across restarts); a different
   * poor solve re-raises the banner. */
  const visible = poorFitNotice != null && fingerprint != null && storedAck !== fingerprint;

  const dismiss = React.useCallback(() => {
    if (poorFitNotice) void acknowledge(noticeFingerprint(poorFitNotice));
  }, [acknowledge, poorFitNotice]);

  const px = poorFitNotice?.meanErrorPx;
  const bannerMessage =
    px != null
      ? tr(
          "The matching points are off by {px}px on average, so seams may show doubled or broken edges. Remove bad points under Points.",
          { px: px.toFixed(1) },
        )
      : tr(
          "The matching points are far off, so seams may show doubled or broken edges. Remove bad points under Points.",
        );

  return {
    /** Non-null while the notice should render. */
    notice: visible ? poorFitNotice : null,
    bannerMessage,
    dismiss,
  };
}
