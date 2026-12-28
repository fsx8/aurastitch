import React from "react";
import { useAppStore } from "../../app/store";
import type { BatchListDetailResponse, BatchListJobResponse } from "../../app/types";
import { useTr } from "../../i18n";
import { projectName } from "../../lib/paths";
import { appInvoke } from "../../runtime";
import {
  RefreshIcon,
  StopIcon,
  ToolbarOpenIcon,
  ToolbarRerunPlayIcon,
  ToolbarSaveIcon,
  TrashIcon,
} from "../icons";
import { PtButton } from "../widgets/PtButton";

/**
 * Batch Stitcher main-window content surface (not a floating
 * window): toolbar (+, trash, save/open pair, ▶ Start, ■ Stop, info) over the real
 * queue commands (`commands/batch.rs` — no mocks on the desktop runtime):
 * `batch_list_get/create`, `batch_queue_start/pause/resume/cancel/status`,
 * `batch_job_retry/cancel/read_log*`. The bottom "Log:" strip shows the
 * selected job's log tail with a clear button.
 *
 * "Save and send to Batch Stitcher" (Create panel) lands here by queueing a
 * job and switching to this surface (the `close_batch_stitcher_when_done`
 * preference can suppress the switch). The browser-mock harness fakes the
 * queue commands for e2e.
 */

type QueueStatus = {
  state_path: string;
  running: boolean;
  paused: boolean;
  cancel_requested: boolean;
  job_id: string | null;
};

const ACTIVE_STATUSES: BatchListJobResponse["status"][] = ["pending", "running", "failed"];

export function BatchStitcherSurface() {
  const tr = useTr();
  const setError = useAppStore((store) => store.setError);
  const projectState = useAppStore((store) => store.projectState);
  const storeBatchLists = useAppStore((store) => store.batchListDetails);
  const storeListPaths = React.useMemo(() => storeBatchLists.map((d) => d.path), [storeBatchLists]);

  const [paths, setPaths] = React.useState<string[]>([]);
  const [details, setDetails] = React.useState<Record<string, BatchListDetailResponse>>({});
  const [selectedPath, setSelectedPath] = React.useState<string | null>(null);
  const [selectedJobId, setSelectedJobId] = React.useState<string | null>(null);
  const [queueStatus, setQueueStatus] = React.useState<QueueStatus | null>(null);
  const [logTail, setLogTail] = React.useState<string>("");

  // Seed from the store (e.g. after "Save and send to Batch Stitcher").
  React.useEffect(() => {
    if (storeListPaths.length === 0) return;
    setPaths((prev) => {
      const next = new Set(prev);
      for (const path of storeListPaths) next.add(path);
      return Array.from(next);
    });
    // A fresh send should land with its list selected (the queue visible).
    setSelectedPath((current) => current ?? storeListPaths[0] ?? null);
  }, [storeListPaths]);

  const refreshList = React.useCallback(
    async (path: string) => {
      try {
        const detail = await appInvoke<BatchListDetailResponse>("batch_list_get", { path });
        setDetails((prev) => ({ ...prev, [path]: detail }));
        return detail;
      } catch (error) {
        setError(String(error));
        return null;
      }
    },
    [setError],
  );

  React.useEffect(() => {
    for (const path of paths) void refreshList(path);
  }, [paths, refreshList]);

  // Poll the queue status of the selected list; while a queue is running,
  // also refresh the list detail so the job table + log strip track the run
  // (batch_queue_start returns immediately and nothing else re-reads the
  // list — without this the table froze on Running until a manual click).
  React.useEffect(() => {
    if (!selectedPath) return;
    let stopped = false;
    let lastStatus: QueueStatus | null = null;
    const poll = async () => {
      try {
        const status = await appInvoke<QueueStatus>("batch_queue_status", {
          state_path: selectedPath,
        });
        if (stopped) return;
        const wasRunning = lastStatus?.running ?? false;
        lastStatus = status;
        setQueueStatus(status);
        if (status.running || (wasRunning && !status.running)) {
          // While running: live progress. On the running→terminal edge: one
          // final refresh so Done/Failed statuses and the log land.
          void refreshList(selectedPath);
        }
      } catch {
        /* queue status is best-effort */
      }
    };
    void poll();
    const timer = window.setInterval(poll, 2000);
    return () => {
      stopped = true;
      window.clearInterval(timer);
    };
  }, [selectedPath, refreshList]);

  // Load the selected job's log tail.
  React.useEffect(() => {
    setLogTail("");
    const detail = selectedPath ? details[selectedPath] : null;
    const job = detail?.jobs.find((entry) => entry.id === selectedJobId);
    if (!job) return;
    let cancelled = false;
    void (async () => {
      try {
        const tail = await appInvoke<string>("batch_job_read_log", {
          output_dir: job.output_dir,
          max_lines: 200,
        });
        if (!cancelled) setLogTail(tail);
      } catch {
        if (!cancelled) setLogTail("");
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [selectedPath, selectedJobId, details]);

  const detail = selectedPath ? (details[selectedPath] ?? null) : null;
  const selectedJob = detail?.jobs.find((entry) => entry.id === selectedJobId) ?? null;
  const recoveryNotes = React.useMemo(
    () =>
      Array.from(
        new Set(paths.map((path) => details[path]?.recovery_note ?? null).filter((note) => !!note)),
      ),
    [paths, details],
  );
  const running = queueStatus?.running ?? false;
  const paused = queueStatus?.paused ?? false;

  const createList = async () => {
    setError(null);
    try {
      // Default the queue file next to the open project,
      // named after it (`<stem>.panobella-batch`), instead of a bare
      // "Untitled.json" in whatever folder the last dialog visited.
      const projectPath = projectState?.project_path ?? null;
      const stem = projectPath ? projectName(projectPath) : "";
      const defaultName = `${stem || "batch"}.panobella-batch`;
      const defaultDir = projectPath ? projectPath.split("/").slice(0, -1).join("/") : "";
      const out = await appInvoke<string | null>("dialog_save_file", {
        title: tr("New batch queue"),
        default_path: defaultDir ? `${defaultDir}/${defaultName}` : defaultName,
        filters: [{ name: "Batch list", extensions: ["panobella-batch", "json"] }],
      });
      if (!out) return;
      const created = await appInvoke<BatchListDetailResponse>("batch_list_create", { path: out });
      setPaths((prev) => (prev.includes(created.path) ? prev : [...prev, created.path]));
      setDetails((prev) => ({ ...prev, [created.path]: created }));
      setSelectedPath(created.path);
      setSelectedJobId(null);
    } catch (error) {
      setError(String(error));
    }
  };

  const openLists = async () => {
    setError(null);
    try {
      const picked = await appInvoke<string[]>("dialog_open_files", {
        title: tr("Open batch list(s)"),
        multiple: true,
        filters: [
          {
            name: "Batch list",
            extensions: ["json", "batch", "panobella-batch", "aurastitch-batch"],
          },
        ],
      });
      if (!picked.length) return;
      setPaths((prev) => {
        const next = new Set(prev);
        for (const path of picked) next.add(path);
        return Array.from(next);
      });
      setSelectedPath(picked[0] ?? null);
    } catch (error) {
      setError(String(error));
    }
  };

  const deleteSelectedJob = async () => {
    if (!detail || !selectedJob) return;
    setError(null);
    try {
      // The queue API has no per-job remove; cancel the job instead (honest
      // stop over the real commands).
      await appInvoke("batch_job_cancel", { state_path: detail.path, job_id: selectedJob.id });
      await refreshList(detail.path);
    } catch (error) {
      setError(String(error));
    }
  };

  const queueCommand = async (
    command:
      | "batch_queue_start"
      | "batch_queue_pause"
      | "batch_queue_resume"
      | "batch_queue_cancel",
  ) => {
    if (!detail) return;
    setError(null);
    try {
      if (command === "batch_queue_start") {
        await appInvoke<string>("batch_queue_start", { state_path: detail.path, max_attempts: 2 });
      } else {
        await appInvoke(command, { state_path: detail.path });
      }
      const status = await appInvoke<QueueStatus>("batch_queue_status", {
        state_path: detail.path,
      });
      setQueueStatus(status);
      await refreshList(detail.path);
    } catch (error) {
      setError(String(error));
    }
  };

  const retrySelected = async () => {
    if (!detail || !selectedJob) return;
    setError(null);
    try {
      await appInvoke("batch_job_retry", { state_path: detail.path, job_id: selectedJob.id });
      await refreshList(detail.path);
    } catch (error) {
      setError(String(error));
    }
  };

  const statusLabel = (status: BatchListJobResponse["status"]) =>
    tr(
      status === "pending"
        ? "Pending"
        : status === "running"
          ? "Running"
          : status === "done"
            ? "Done"
            : "Failed",
    );

  return (
    <div className="pt-batch" data-testid="batch-stitcher-surface">
      <div className="pt-batch-toolbar" role="toolbar" aria-label={tr("Batch Stitcher")}>
        <PtButton
          ariaLabel={tr("New batch queue")}
          title={tr("New batch queue")}
          onClick={() => void createList()}
        >
          +
        </PtButton>
        <PtButton
          ariaLabel={tr("Cancel selected job")}
          title={selectedJob ? tr("Cancels the selected job.") : tr("Select a job first.")}
          disabled={!selectedJob}
          onClick={() => void deleteSelectedJob()}
        >
          <TrashIcon size={14} />
        </PtButton>
        <span className="pt-batch-separator" />
        <PtButton
          ariaLabel={tr("Save batch list")}
          title={tr(
            "Batch lists are saved atomically as they change; the file lives at the listed path.",
          )}
          disabled={!detail}
          onClick={() => void refreshList(detail!.path)}
        >
          <ToolbarSaveIcon size={14} />
        </PtButton>
        <PtButton
          ariaLabel={tr("Open batch list")}
          title={tr("Open batch list(s)")}
          onClick={() => void openLists()}
        >
          <ToolbarOpenIcon size={14} />
        </PtButton>
        <span className="pt-batch-separator" />
        <PtButton
          ariaLabel={
            running ? (paused ? tr("Resume queue") : tr("Queue running")) : tr("Start queue")
          }
          title={
            !detail
              ? tr("Open or create a batch list first.")
              : running
                ? paused
                  ? tr("Resumes the paused queue.")
                  : tr("The queue is already running.")
                : tr("Runs every pending job of this batch list.")
          }
          disabled={!detail || (running && !paused)}
          className="pt-batch-start"
          onClick={() =>
            void (running && paused
              ? queueCommand("batch_queue_resume")
              : queueCommand("batch_queue_start"))
          }
        >
          <ToolbarRerunPlayIcon size={14} />
        </PtButton>
        <PtButton
          ariaLabel={paused ? tr("Stop queue") : tr("Pause queue")}
          title={!running ? tr("The queue is not running.") : tr("Pauses/stops the running queue.")}
          disabled={!running}
          onClick={() => void queueCommand(paused ? "batch_queue_cancel" : "batch_queue_pause")}
        >
          <StopIcon size={14} />
        </PtButton>
        <span className="pt-batch-separator" />
        <PtButton
          ariaLabel={tr("Retry selected job")}
          title={selectedJob ? tr("Re-queues the selected job.") : tr("Select a job first.")}
          disabled={!selectedJob || !ACTIVE_STATUSES.includes(selectedJob.status)}
          onClick={() => void retrySelected()}
        >
          <RefreshIcon size={14} />
        </PtButton>
        <PtButton
          ariaLabel={tr("Queue info")}
          title={
            detail
              ? `${detail.path} — ${detail.pending_jobs} pending / ${detail.done_jobs} done / ${detail.failed_jobs} failed`
              : tr("Open or create a batch list first.")
          }
          disabled={!detail}
        >
          ⓘ
        </PtButton>
        <div className="pt-batch-paths" role="tablist" aria-label={tr("Open batch lists")}>
          {paths.map((path) => (
            <button
              key={path}
              type="button"
              role="tab"
              aria-selected={path === selectedPath}
              className={
                path === selectedPath ? "pt-batch-path pt-batch-path-active" : "pt-batch-path"
              }
              onClick={() => {
                setSelectedPath(path);
                setSelectedJobId(null);
              }}
              title={path}
            >
              {path.split("/").pop() ?? path}
            </button>
          ))}
        </div>
      </div>

      <div className="pt-batch-table-wrap">
        {/* Backend recovery notes for the open lists (temp-snapshot recovery
            surfaced where the queue is shown — former Batch Center banner). */}
        {recoveryNotes.map((note) => (
          <div
            key={note}
            className="pt-batch-empty"
            role="status"
            data-testid="batch-recovery-note"
          >
            {note}
          </div>
        ))}
        {detail ? (
          <table className="pt-batch-table" data-testid="batch-queue-table">
            <thead>
              <tr>
                <th>#</th>
                <th>{tr("Name")}</th>
                <th>{tr("Project")}</th>
                <th>{tr("Output directory")}</th>
                <th>{tr("Status")}</th>
                <th>{tr("Attempts")}</th>
              </tr>
            </thead>
            <tbody>
              {detail.jobs.map((job, index) => (
                <tr
                  key={job.id}
                  className={job.id === selectedJobId ? "pt-batch-row-selected" : undefined}
                  onClick={() => setSelectedJobId(job.id)}
                  data-testid={`batch-job-row-${job.id}`}
                >
                  <td>{index + 1}</td>
                  <td>{job.name || job.id}</td>
                  <td className="pt-batch-path-cell" title={job.project_path}>
                    {job.project_path}
                  </td>
                  <td className="pt-batch-path-cell" title={job.output_dir}>
                    {job.output_dir}
                  </td>
                  <td>{statusLabel(job.status)}</td>
                  <td>{job.attempts}</td>
                </tr>
              ))}
              {detail.jobs.length === 0 ? (
                <tr>
                  <td colSpan={6} className="pt-batch-empty">
                    {tr(
                      "The queue is empty. Send a project with “Save and send to Batch Stitcher”.",
                    )}
                  </td>
                </tr>
              ) : null}
            </tbody>
          </table>
        ) : (
          <div className="pt-batch-empty" data-testid="batch-empty-state">
            {tr(
              "No batch list open. Create one with “+”, open one with the folder button, or send a project from the Create Panorama panel.",
            )}
          </div>
        )}
      </div>

      <div className="pt-batch-log" data-testid="batch-log-strip">
        <span className="pt-batch-log-label">{tr("Log:")}</span>
        <PtButton
          ariaLabel={tr("Clear log")}
          title={tr("Clears the log strip (the on-disk job log is kept).")}
          onClick={() => setLogTail("")}
        >
          <TrashIcon size={14} />
        </PtButton>
        <pre className="pt-batch-log-text">{logTail}</pre>
      </div>
    </div>
  );
}
