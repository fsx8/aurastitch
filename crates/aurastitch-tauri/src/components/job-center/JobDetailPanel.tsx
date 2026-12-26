import React from "react";
import { copyTextToClipboard } from "../../lib/clipboard";
import { PluginRunsSummary } from "./PluginRunsSummary";
import type {
  JobDetail,
  ParsedJobResult,
  TrFn,
} from "./types";

function downloadTextFile(filename: string, text: string) {
  const blob = new Blob([text], { type: "application/json;charset=utf-8" });
  const href = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = href;
  anchor.download = filename;
  document.body.appendChild(anchor);
  anchor.click();
  document.body.removeChild(anchor);
  URL.revokeObjectURL(href);
}

export const JobDetailPanel = React.memo(function JobDetailPanel(props: {
  detail: JobDetail;
  parsedResult: ParsedJobResult | null;
  outputPath: string | null;
  openError: string | null;
  copyStatus: string | null;
  externalEditors: Array<{ id: string; name: string }>;
  selectedEditorId: string;
  setSelectedEditorId: (value: string) => void;
  setCopyStatus: (value: string | null) => void;
  tr: TrFn;
  statusLabel: (status: JobDetail["job"]["status"]) => string;
  onOpenPath: (path: string) => void;
  onOpenFolder: (path: string) => void;
  onOpenInEditor: (path: string) => void;
}) {
  const { detail, parsedResult, outputPath } = props;

  return (
    <div className="mt-2.5 rounded-box border border-base-300 bg-base-100 p-3">
      <div className="mb-1.5 text-sm font-semibold">{props.tr("Job detail")}</div>
      <div className="mb-2 text-xs text-base-content/60">
        {detail.job.kind} · {props.statusLabel(detail.job.status)}
      </div>

      {parsedResult?.runReportJsonText ? (
        <div className="mb-2 flex flex-wrap gap-2">
          <button
            onClick={async () => {
              try {
                await copyTextToClipboard(parsedResult.runReportJsonText ?? "");
                props.setCopyStatus(props.tr("Copied run report JSON."));
              } catch {
                props.setCopyStatus(props.tr("Copy failed."));
              }
            }}
            aria-label={props.tr("Copy run report")}
            className="btn btn-outline btn-xs"
          >
            {props.tr("Copy run report")}
          </button>
          <button
            onClick={() => {
              if (!parsedResult.runReportJsonText) return;
              downloadTextFile(
                `${detail.job.id}-run-report.json`,
                parsedResult.runReportJsonText
              );
              props.setCopyStatus(props.tr("Downloaded run report JSON."));
            }}
            aria-label={props.tr("Export run report")}
            className="btn btn-outline btn-xs"
          >
            {props.tr("Export run report")}
          </button>
          {props.copyStatus ? (
            <div className="text-xs text-success">{props.copyStatus}</div>
          ) : null}
        </div>
      ) : null}

      {detail.logs?.length ? (
        <pre
          aria-label="job-logs"
          className="m-0 max-h-[180px] overflow-auto whitespace-pre-wrap rounded-md bg-neutral p-2 text-[10px] leading-[1.35] text-neutral-content"
        >
          {detail.logs
            .slice(-200)
            .map((line) => `${line.ts ?? ""} ${line.level.toUpperCase()} ${line.message}`)
            .join("\n")}
        </pre>
      ) : (
        <div className="text-sm text-base-content/45">{props.tr("(no logs)")}</div>
      )}

      {parsedResult?.timingsStages ? (
        <div className="mt-2.5">
          <div className="text-sm font-semibold">{props.tr("Timings")}</div>
          <div className="mt-1.5 grid gap-1 text-xs text-base-content/70">
            {Object.entries(parsedResult.timingsStages)
              .filter(([, value]) => typeof value === "number" && Number.isFinite(value))
              .sort((a, b) => b[1] - a[1])
              .slice(0, 12)
              .map(([key, value]) => (
                <div key={key}>
                  {key}: {Math.round(value)}ms
                </div>
              ))}
          </div>
        </div>
      ) : null}

      {parsedResult?.pipeline ? (
        <div className="mt-2.5">
          <div className="text-sm font-semibold">{props.tr("Pipeline choices")}</div>
          <pre className="mt-1.5 max-h-[120px] overflow-auto whitespace-pre-wrap rounded-lg border border-base-300 bg-base-200 p-2 text-[10px]">
            {JSON.stringify(parsedResult.pipeline, null, 2)}
          </pre>
        </div>
      ) : null}

      {parsedResult?.postProcess ? (
        <div className="mt-2.5 grid gap-1 text-xs text-base-content/70">
          <div className="text-sm font-semibold text-base-content">
            {props.tr("Key settings")}
          </div>
          <div>
            {props.tr("HDR workflow")}: {String(parsedResult.postProcess.hdr_workflow ?? "")}
          </div>
          {parsedResult.postProcess.hdr_exposure_ev != null ? (
            <div>
              {props.tr("HDR exposure EV")}:{" "}
              {String(parsedResult.postProcess.hdr_exposure_ev)}
            </div>
          ) : null}
          {parsedResult.postProcess.tone_curve_strength != null ? (
            <div>
              {props.tr("Tone curve")}:{" "}
              {String(parsedResult.postProcess.tone_curve_strength)}
            </div>
          ) : null}
          {parsedResult.postProcess.saturation != null ? (
            <div>
              {props.tr("Saturation")}: {String(parsedResult.postProcess.saturation)}
            </div>
          ) : null}
        </div>
      ) : null}

      {parsedResult?.outputPath || parsedResult?.gpu ? (
        <div className="mt-2 grid gap-1 text-xs text-base-content/70">
          {outputPath ? <div>{props.tr("Output: {path}", { path: outputPath })}</div> : null}
          {outputPath ? (
            <div className="flex flex-wrap gap-2">
              <button
                onClick={() => props.onOpenPath(outputPath)}
                aria-label={props.tr("Open output")}
                className="btn btn-outline btn-xs"
              >
                {props.tr("Open output")}
              </button>
              <button
                onClick={() => props.onOpenInEditor(outputPath)}
                aria-label={props.tr("Open in editor")}
                className="btn btn-outline btn-xs"
              >
                {props.tr("Open in editor")}
              </button>
              {props.externalEditors.length > 0 ? (
                <select
                  aria-label="open-in-editor-select"
                  value={props.selectedEditorId}
                  onChange={(event) => props.setSelectedEditorId(event.target.value)}
                  className="select select-bordered select-xs"
                >
                  {props.externalEditors.map((editor) => (
                    <option key={editor.id} value={editor.id}>
                      {editor.name}
                    </option>
                  ))}
                </select>
              ) : null}
              <button
                onClick={() => props.onOpenFolder(outputPath)}
                aria-label={props.tr("Open containing folder")}
                className="btn btn-outline btn-xs"
              >
                {props.tr("Open folder")}
              </button>
            </div>
          ) : null}
          {props.openError ? (
            <div role="alert" className="text-error">
              {props.tr("Open action failed: {message}", { message: props.openError })}
            </div>
          ) : null}
          {parsedResult.gpu ? (
            <div>
              {props.tr("GPU: {mode}", {
                mode: parsedResult.gpu.used ? props.tr("used") : props.tr("fallback"),
              })}
              {parsedResult.gpu.selected_device_name
                ? ` · ${parsedResult.gpu.selected_device_name}`
                : ""}
              {parsedResult.gpu.selected_backend
                ? ` (${parsedResult.gpu.selected_backend})`
                : ""}
              {parsedResult.gpu.selected_device_id
                ? ` · ${parsedResult.gpu.selected_device_id}`
                : ""}
              {!parsedResult.gpu.used && parsedResult.gpu.fallback_reason
                ? ` · ${parsedResult.gpu.fallback_reason}`
                : ""}
            </div>
          ) : null}
        </div>
      ) : null}

      {parsedResult?.hooks ? (
        <div className="mt-2.5">
          <div className="text-sm font-semibold">{props.tr("Hooks")}</div>
          <div className="mt-1.5 grid gap-1 text-xs text-base-content/70">
            {parsedResult.hooks.stage ? (
              <div>{props.tr("Stage")}: {String(parsedResult.hooks.stage)}</div>
            ) : null}
            {parsedResult.hooks.output_sha256 ? (
              <div>
                {props.tr("Output SHA-256")}: {String(parsedResult.hooks.output_sha256)}
              </div>
            ) : null}
            {parsedResult.hooks.events ? (
              <div>{props.tr("Events")}: {String(parsedResult.hooks.events)}</div>
            ) : null}
            {Array.isArray(parsedResult.hooks.sources) &&
            parsedResult.hooks.sources.length > 0 ? (
              <div>
                {props.tr("Sources")}:{" "}
                {parsedResult.hooks.sources
                  .map((source) =>
                    typeof source === "string" ? source : String(source.path ?? source)
                  )
                  .join(", ")}
              </div>
            ) : null}
            {Array.isArray(parsedResult.hooks.preview) &&
            parsedResult.hooks.preview.length > 0 ? (
              <pre className="m-0 max-h-[120px] overflow-auto whitespace-pre-wrap rounded-lg border border-base-300 bg-base-200 p-2 text-[10px]">
                {JSON.stringify(parsedResult.hooks.preview, null, 2)}
              </pre>
            ) : null}
            <div className="flex flex-wrap gap-2">
              {parsedResult.hooks.artifacts_dir ? (
                <button
                  onClick={() => props.onOpenPath(String(parsedResult.hooks?.artifacts_dir))}
                  className="btn btn-outline btn-xs"
                >
                  {props.tr("Open hook artifacts")}
                </button>
              ) : null}
              {parsedResult.hooks.events ? (
                <button
                  onClick={() => props.onOpenPath(String(parsedResult.hooks?.events))}
                  className="btn btn-outline btn-xs"
                >
                  {props.tr("Open hook events")}
                </button>
              ) : null}
            </div>
          </div>
        </div>
      ) : null}

      {parsedResult?.pluginRuns?.length ? (
        <div className="mt-2.5">
          <div className="text-sm font-semibold">{props.tr("Plugins / adapters")}</div>
          <PluginRunsSummary runs={parsedResult.pluginRuns} tr={props.tr} />
        </div>
      ) : null}
    </div>
  );
});
