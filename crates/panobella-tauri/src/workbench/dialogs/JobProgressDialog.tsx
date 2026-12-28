import React from "react";
import { isAlignJobKind, JOB_KINDS } from "../../app/jobKinds";
import { appInvoke } from "../../app/runtime";
import { useAppStore } from "../../app/store";
import type { JobSummary } from "../../app/types";
import { k, useTr } from "../../i18n";
import { PtButton } from "../widgets/PtButton";

/**
 * Modal progress dialog:
 * align/optimize/create show a small modal with a progress bar while the job
 * runs — replacing the retired operations tray. Cancel maps to the existing
 * `job_cancel` command; "Job History…" opens the post-hoc inspection dialog;
 * "Run in Background" dismisses the modal for THIS job (a new job re-opens
 * it).
 *
 * Opening rule: a job of a progress kind whose `started_at` postdates this
 * mount auto-raises the dialog (jobs from the boot `jobs_list` snapshot —
 * e.g. stale queued entries — never pop a modal). While a job is tracked the
 * dialog also polls `jobs_list` (the event stream stays primary; the poll
 * keeps the dialog honest if an event is missed).
 *
 * Alive-while-slow mitigation (ux-review): long phases (feature
 * extraction, final render) sit on one progress value for minutes and the
 * determinate bar reads as frozen. The dialog therefore (1) ticks an elapsed
 * readout next to the percentage and (2) renders the bar with an animated
 * stripe overlay once no progress signal (status/progress/message) has
 * arrived for a while, keeping the last percentage as text — frontend-only;
 * the Rust progress reporting is untouched.
 */

/** Job kinds that raise the modal progress dialog (align/optimize/create). */
export const PROGRESS_JOB_KINDS: readonly string[] = [
  JOB_KINDS.alignImages,
  JOB_KINDS.optimize,
  JOB_KINDS.createPanorama,
];

/** No progress signal for this long switches the bar to the striped style. */
const STALLED_AFTER_MS = 5000;

const TERMINAL_STATUSES: readonly JobSummary["status"][] = ["succeeded", "failed", "canceled"];

function isProgressJob(job: JobSummary): boolean {
  return PROGRESS_JOB_KINDS.includes(job.kind) && !TERMINAL_STATUSES.includes(job.status);
}

function progressTitle(kind: string, tr: (key: string) => string): string {
  if (kind === JOB_KINDS.optimize) return tr("Optimizing project");
  if (kind === JOB_KINDS.createPanorama) return tr("Creating panorama");
  return tr("Aligning images");
}

/**
 * Friendly stage names for the pipeline's progress callbacks (ux-review
 * S4-2): the engine reports stable internal stage ids ("render_preview",
 * "observations", …) and the dialog used to show them verbatim. Unknown ids
 * fall through so new backend stages never render a blank line. Percentages
 * are per-stage boundaries (each stage reports once at its start), which is
 * why the bar sits at a round percent for a whole stage.
 */
const STAGE_LABELS: Record<string, string> = {
  // k() markers: the labels render through tr(known) with a dynamic key the
  // extractor cannot see — same convention as the Create panel's format
  // entries. "Aligning images" is already a tr() literal in progressTitle.
  load_images: k("Loading images"),
  planar_align: k("Aligning images"),
  planar_render_preview: k("Rendering preview"),
  observations: k("Detecting features and matching control points"),
  bundle_adjust: k("Optimizing camera positions"),
  exposure: k("Balancing exposure"),
  vignetting: k("Correcting vignetting"),
  localwarp: k("Computing local warp"),
  deghost: k("Screening for moving objects"),
  seam: k("Finding the seam"),
  render_preview: k("Rendering preview"),
  render_final: k("Rendering the panorama"),
  done: k("Finishing"),
};

/** Map an engine stage id to its user-facing label; unknown ids pass through. */
function stageLabel(message: string, tr: (key: string) => string): string {
  const known = STAGE_LABELS[message];
  return known ? tr(known) : message;
}

/** Compact ticking elapsed readout: "42 s", then "3 m 05 s". */
function formatElapsed(ms: number): string {
  const totalSeconds = Math.max(0, Math.floor(ms / 1000));
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (minutes === 0) return `${seconds} s`;
  return `${minutes} m ${String(seconds).padStart(2, "0")} s`;
}

export function JobProgressDialog(props: {
  /** The Picture window shows alignment on its stage. */
  withoutAlign?: boolean;
}) {
  const tr = useTr();
  const { withoutAlign } = props;
  const jobs = useAppStore((store) => store.jobs);
  const setJobs = useAppStore((store) => store.setJobs);
  const setPanobellaDialogOpen = useAppStore((store) => store.setPanobellaDialogOpen);
  const setError = useAppStore((store) => store.setError);

  /** Tracked job id (drives the modal + the poll); null = nothing tracked. */
  const [trackedJobId, setTrackedJobId] = React.useState<string | null>(null);
  /** "Run in Background" dismissal for the current job. */
  const [dismissedJobId, setDismissedJobId] = React.useState<string | null>(null);
  /** Jobs whose run started before this mount (boot snapshot) never open the
   * modal; stamped by the first effect (impure Date.now stays out of render). */
  const mountTimeRef = React.useRef<number | null>(null);
  /** Job ids this dialog already raised the modal for (never re-open one). */
  const openedIdsRef = React.useRef<Set<string>>(new Set());
  /** Last time the tracked job's progress signal changed (stall clock);
   * stamped by an effect — impure Date.now stays out of render. */
  const [lastProgressChangeMs, setLastProgressChangeMs] = React.useState<number | null>(null);
  /** Ticking clock for the elapsed readout + the staleness check. */
  const [nowMs, setNowMs] = React.useState<number>(() => Date.now());

  React.useEffect(() => {
    if (mountTimeRef.current === null) mountTimeRef.current = Date.now();
  }, []);

  // Auto-open for progress-kind jobs that started after this mount (stale
  // boot-snapshot jobs must not pop a modal); each job opens at most once —
  // a "Run in Background" dismissal is per job, a newer job re-raises it.
  React.useEffect(() => {
    const mountMs = mountTimeRef.current ?? Number.MAX_SAFE_INTEGER;
    const fresh = jobs.find(
      (job) =>
        isProgressJob(job) &&
        !(withoutAlign && isAlignJobKind(job.kind)) &&
        Date.parse(job.started_at ?? "") >= mountMs &&
        !openedIdsRef.current.has(job.id) &&
        job.id !== dismissedJobId,
    );
    if (fresh) {
      openedIdsRef.current.add(fresh.id);
      setTrackedJobId(fresh.id);
    }
  }, [withoutAlign, jobs, dismissedJobId]);

  const trackedJob = React.useMemo(
    () => jobs.find((job) => job.id === trackedJobId) ?? null,
    [jobs, trackedJobId],
  );

  // Close the modal when the tracked job reaches a terminal state; surface
  // failures through the shared error strip (the Job History dialog holds
  // the full log).
  React.useEffect(() => {
    if (!trackedJobId) return;
    const job = jobs.find((candidate) => candidate.id === trackedJobId);
    if (job && TERMINAL_STATUSES.includes(job.status)) {
      if (job.status === "failed") {
        setError(
          tr("{kind} failed: {message}", {
            kind: progressTitle(job.kind, tr),
            message: job.message ?? tr("(no message)"),
          }),
        );
      }
      setTrackedJobId(null);
      setDismissedJobId(null);
    }
  }, [jobs, trackedJobId, setError, tr]);

  // Poll while tracking: keeps progress honest even if a job event is missed.
  React.useEffect(() => {
    if (!trackedJobId) return;
    let stopped = false;
    const poll = async () => {
      try {
        const list = await appInvoke<JobSummary[]>("jobs_list");
        if (stopped) return;
        const next = list.find((candidate) => candidate.id === trackedJobId);
        if (!next) return;
        setJobs((prev) => {
          const idx = prev.findIndex((candidate) => candidate.id === trackedJobId);
          if (idx === -1) return prev;
          if (prev[idx] === next) return prev;
          const merged = prev.slice();
          merged[idx] = next;
          return merged;
        });
      } catch {
        /* best-effort poll */
      }
    };
    const timer = window.setInterval(() => void poll(), 500);
    return () => {
      stopped = true;
      window.clearInterval(timer);
    };
  }, [trackedJobId, setJobs]);

  // Stall clock: any change to the job's visible progress signal (a new
  // progress value or stage message) counts as "alive" and resets it.
  const progressSignal = trackedJob
    ? `${trackedJob.status}|${trackedJob.progress}|${trackedJob.message ?? ""}`
    : null;
  React.useEffect(() => {
    setLastProgressChangeMs(Date.now());
  }, [progressSignal]);

  // Ticker: refreshes the elapsed readout and the staleness check while
  // the modal tracks a job.
  React.useEffect(() => {
    if (!trackedJobId) return;
    const timer = window.setInterval(() => setNowMs(Date.now()), 500);
    return () => window.clearInterval(timer);
  }, [trackedJobId]);

  const cancel = async () => {
    if (!trackedJobId) return;
    try {
      await appInvoke("job_cancel", { job_id: trackedJobId });
    } catch (error) {
      setError(String(error));
    }
  };

  if (!trackedJob || dismissedJobId === trackedJob.id) return null;
  const pct = Math.round((Number.isFinite(trackedJob.progress) ? trackedJob.progress : 0) * 100);
  const running = trackedJob.status === "running";
  const startedMs = Date.parse(trackedJob.started_at ?? "");
  const elapsedMs = Number.isFinite(startedMs) ? Math.max(0, nowMs - startedMs) : 0;
  const stalled =
    running && lastProgressChangeMs !== null && nowMs - lastProgressChangeMs >= STALLED_AFTER_MS;

  return (
    <div
      className="pt-alert-backdrop"
      role="presentation"
      data-testid="job-progress-dialog"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) setDismissedJobId(trackedJob.id);
      }}
    >
      <div
        role="alertdialog"
        aria-modal="true"
        aria-label={progressTitle(trackedJob.kind, tr)}
        className="pt-alert"
      >
        <div className="pt-alert-title">
          <span>{progressTitle(trackedJob.kind, tr)}</span>
        </div>
        <div className="pt-alert-message">
          {trackedJob.message ? stageLabel(trackedJob.message, tr) : tr("Working…")}
        </div>
        <div
          className={stalled ? "pt-progress-track pt-progress-stalled" : "pt-progress-track"}
          role="progressbar"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={pct}
          aria-label={progressTitle(trackedJob.kind, tr)}
        >
          <div className="pt-progress-fill" style={{ width: `${pct}%` }} />
        </div>
        <div className="pt-alert-buttons">
          <span className="pt-progress-pct">
            {pct}%{stalled ? ` · ${tr("Still working…")}` : ""}
          </span>
          <span className="pt-progress-elapsed" title={tr("Time since the job started.")}>
            {formatElapsed(elapsedMs)}
          </span>
          <div className="flex-1" />
          <PtButton
            onClick={() => void cancel()}
            disabled={!running}
            title={running ? tr("Cancels the job.") : tr("The job has not started yet.")}
          >
            {tr("Cancel")}
          </PtButton>
          <PtButton
            onClick={() => {
              setPanobellaDialogOpen("job_history", true);
              setDismissedJobId(trackedJob.id);
            }}
            title={tr("Opens the Job History dialog for logs and past jobs.")}
          >
            {tr("Job History…")}
          </PtButton>
          <PtButton
            variant="primary"
            onClick={() => setDismissedJobId(trackedJob.id)}
            title={tr("Closes this dialog; the job keeps running and Job History tracks it.")}
          >
            {tr("Run in Background")}
          </PtButton>
        </div>
      </div>
    </div>
  );
}
