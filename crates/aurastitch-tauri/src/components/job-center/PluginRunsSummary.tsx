import React from "react";
import type { JobPluginRun, TrFn } from "./types";

export function PluginRunsSummary(props: {
  runs: JobPluginRun[];
  tr: TrFn;
}) {
  return (
    <div className="mt-1.5 grid gap-2">
      {props.runs.map((run, idx) => (
        <div
          key={`${run.plugin_id ?? idx}-${idx}`}
          className="rounded-box border border-base-300 bg-base-200/70 p-2"
        >
          <div className="text-xs font-semibold">
            {String(run.kind ?? "plugin")} - {String(run.plugin_id ?? "unknown")}
          </div>
          <div
            className={`mt-1 text-xs ${run.deterministic ? "text-success" : "text-warning"}`}
          >
            {run.deterministic ? props.tr("Deterministic") : props.tr("Non-deterministic")}
            {run.non_determinism_reason ? ` - ${String(run.non_determinism_reason)}` : ""}
          </div>
          {run.input_digest_sha256 || run.output_digest_sha256 ? (
            <div className="mt-1 grid gap-0.5 text-[10px] text-base-content/60">
              {run.input_digest_sha256 ? (
                <div>
                  {props.tr("Inputs")}: {String(run.input_digest_sha256)}
                </div>
              ) : null}
              {run.output_digest_sha256 ? (
                <div>
                  {props.tr("Outputs")}: {String(run.output_digest_sha256)}
                </div>
              ) : null}
            </div>
          ) : null}
          {Array.isArray(run.tool_versions) && run.tool_versions.length > 0 ? (
            <div className="mt-1.5 grid gap-1">
              {run.tool_versions.map((tool, toolIdx: number) => (
                <div
                  key={`${tool.tool_id ?? toolIdx}-${toolIdx}`}
                  className="text-[10px] text-base-content/60"
                >
                  {String(tool.tool_id ?? "tool")}:{" "}
                  {tool.verified ? props.tr("verified") : props.tr("unverified")}
                  {tool.pinned_version
                    ? ` - ${props.tr("pinned")} ${String(tool.pinned_version)}`
                    : ""}
                  {tool.reported_version
                    ? ` - ${props.tr("reported")} ${String(tool.reported_version)}`
                    : ""}
                </div>
              ))}
            </div>
          ) : null}
        </div>
      ))}
    </div>
  );
}
