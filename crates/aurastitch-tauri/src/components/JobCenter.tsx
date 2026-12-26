import React from "react";
import { appInvoke } from "./runtime";
import { useTr } from "../i18n";
import { useAsyncErrorHandler } from "../lib/useAsyncErrorHandler";
import { JobDetailPanel } from "./job-center/JobDetailPanel";
import { JobList } from "./job-center/JobList";
import { parseJobResult } from "./job-center/parse";
import type {
  ExternalToolsConfigResponse,
  JobDetail,
  JobSummary,
} from "./job-center/types";

export type { JobDetail, JobSummary };

export function JobCenter(props: {
  jobs: JobSummary[];
  selectedJobId: string | null;
  onSelect: (id: string) => void;
  onCancel: (id: string) => void;
  detail: JobDetail | null;
}) {
  const tr = useTr();
  const [openError, setOpenError] = React.useState<string | null>(null);
  const [copyStatus, setCopyStatus] = React.useState<string | null>(null);
  const { handleError } = useAsyncErrorHandler(setOpenError);
  const [externalEditors, setExternalEditors] = React.useState<
    Array<{ id: string; name: string }>
  >([]);
  const [selectedEditorId, setSelectedEditorId] = React.useState<string>("");
  const jobs = React.useMemo(
    () =>
      props.jobs
        .slice()
        .sort((a, b) => (b.started_at ?? "").localeCompare(a.started_at ?? "")),
    [props.jobs]
  );
  const parsedResult = parseJobResult(props.detail?.result_json ?? null);
  const outputPath = parsedResult?.outputPath ?? null;

  React.useEffect(() => {
    appInvoke<ExternalToolsConfigResponse>("external_tools_get_config")
      .then((resp) => {
        const editors = Array.isArray(resp?.data?.editors)
          ? resp.data.editors.map((editor) => ({
              id: String(editor.id),
              name: String(editor.name ?? editor.id),
            }))
          : [];
        setExternalEditors(editors);
        setSelectedEditorId((prev) =>
          prev && editors.some((editor) => editor.id === prev)
            ? prev
            : (editors[0]?.id ?? "")
        );
      })
      .catch(() => {
        setExternalEditors([]);
        setSelectedEditorId("");
      });
  }, []);

  React.useEffect(() => {
    setOpenError(null);
    setCopyStatus(null);
  }, [props.selectedJobId, props.detail?.result_json]);

  async function runOpenAction(command: "open_path" | "open_containing_folder", path: string) {
    setOpenError(null);
    try {
      await appInvoke(command, { path });
    } catch (err) {
      const message = handleError(err);
      if (!message) {
        setOpenError(tr("Open action failed."));
      }
    }
  }

  async function runEditorOpenAction(path: string) {
    setOpenError(null);
    try {
      await appInvoke("external_tools_open_path", {
        path,
        editor_id: selectedEditorId || null,
      });
    } catch (err) {
      const message = handleError(err);
      if (!message) {
        setOpenError(tr("Open action failed."));
      }
    }
  }

  function statusLabel(status: JobSummary["status"]): string {
    if (status === "queued") return tr("Queued");
    if (status === "running") return tr("Running");
    if (status === "succeeded") return tr("Succeeded");
    if (status === "failed") return tr("Failed");
    if (status === "canceled") return tr("Canceled");
    return status;
  }

  return (
    <div className="mt-4">
      <div className="mb-2 text-xs font-semibold uppercase tracking-[0.16em] text-base-content/60">
        {tr("Jobs")}
      </div>

      <JobList
        jobs={jobs}
        selectedJobId={props.selectedJobId}
        tr={tr}
        onSelect={props.onSelect}
        onCancel={props.onCancel}
        statusLabel={statusLabel}
      />

      {props.detail ? (
        <JobDetailPanel
          detail={props.detail}
          parsedResult={parsedResult}
          outputPath={outputPath}
          openError={openError}
          copyStatus={copyStatus}
          externalEditors={externalEditors}
          selectedEditorId={selectedEditorId}
          setSelectedEditorId={setSelectedEditorId}
          setCopyStatus={setCopyStatus}
          tr={tr}
          statusLabel={statusLabel}
          onOpenPath={(path) => {
            void runOpenAction("open_path", path);
          }}
          onOpenFolder={(path) => {
            void runOpenAction("open_containing_folder", path);
          }}
          onOpenInEditor={(path) => {
            void runEditorOpenAction(path);
          }}
        />
      ) : null}
    </div>
  );
}
