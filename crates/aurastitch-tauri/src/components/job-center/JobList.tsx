import React from "react";
import type { JobSummary, TrFn } from "./types";

export const JobList = React.memo(function JobList(props: {
  jobs: JobSummary[];
  selectedJobId: string | null;
  tr: TrFn;
  onSelect: (jobId: string) => void;
  onCancel: (jobId: string) => void;
  statusLabel: (status: JobSummary["status"]) => string;
}) {
  if (props.jobs.length === 0) {
    return <div className="text-sm text-base-content/45">{props.tr("(none)")}</div>;
  }

  return (
    <div className="flex flex-col gap-2">
      {props.jobs.map((job) => {
        const selected = props.selectedJobId === job.id;
        const progressPct = Math.round(
          (Number.isFinite(job.progress) ? job.progress : 0) * 100
        );
        return (
          <div
            key={job.id}
            className={`rounded-box border p-2 ${
              selected ? "border-primary/30 bg-primary/10" : "border-base-300 bg-base-100"
            }`}
          >
            <div className="flex items-center gap-2">
              <button
                onClick={() => props.onSelect(job.id)}
                className="flex-1 cursor-pointer border-0 bg-transparent p-0 text-left"
                aria-label={props.tr("Open job {kind}", { kind: job.kind })}
              >
                <div className="text-sm font-semibold">{job.kind}</div>
                <div className="text-xs text-base-content/60">
                  {props.statusLabel(job.status)} · {progressPct}%
                  {job.message ? ` · ${job.message}` : ""}
                </div>
              </button>

              {(job.status === "queued" || job.status === "running") && (
                <button
                  onClick={() => props.onCancel(job.id)}
                  aria-label={props.tr("Cancel job {kind}", { kind: job.kind })}
                  className="btn btn-outline btn-xs"
                >
                  {props.tr("Cancel")}
                </button>
              )}
            </div>
          </div>
        );
      })}
    </div>
  );
});
