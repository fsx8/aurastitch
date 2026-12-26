import React from "react";
import { appInvoke } from "../runtime";
import { useTr } from "../../i18n";
import { copyTextToClipboard } from "../../lib/clipboard";

const copyText = copyTextToClipboard;

type ValidationIssue = {
  severity: string;
  code: string;
  message: string;
};

type ValidationFileReport = {
  path: string;
  kind: string;
  issues?: ValidationIssue[];
};

type ValidationReport = {
  summary?: {
    files_total?: number;
    files_ok?: number;
    errors?: number;
    warnings?: number;
  };
  files?: ValidationFileReport[];
};

type ValidationIssueItem = {
  path: string;
  kind: string;
  severity: string;
  code: string;
  message: string;
  category: string;
  helpId: string;
  nextSteps: string[];
};

function normalizePath(p: string): string {
  return String(p ?? "").replace(/\\/g, "/");
}

function safeArray<T>(v: unknown): T[] {
  return Array.isArray(v) ? (v as T[]) : [];
}

function categoryForIssue(code: string, kind: string): string {
  const lower = code.toLowerCase();
  if (lower.startsWith("xmp.")) return "Metadata";
  if (lower.startsWith("icc.")) return "Color";
  if (lower.startsWith("tiff.") || lower.startsWith("exr.")) return "Container";
  if (lower.includes("pto") || lower.includes("pts") || lower.includes("panotools") || kind === "pto" || kind === "pts") return "Interop";
  return "Validation";
}

function helpIdForIssue(code: string, kind: string): string {
  const lower = code.toLowerCase();
  if (lower.includes("pto") || lower.includes("pts") || lower.includes("panotools") || kind === "pto" || kind === "pts") {
    return "help.compatibility_interop";
  }
  if (lower.startsWith("xmp.") || lower.startsWith("icc.")) {
    return "help.compatibility_outputs";
  }
  return "help.compatibility_validation";
}

function nextStepsForIssue(code: string, kind: string): string[] {
  const lower = code.toLowerCase();
  if (lower === "xmp.photosphere_missing") {
    return ["Re-export the panorama with Photo Sphere / GPano metadata enabled.", "Open the compatibility outputs notes to confirm the required tags."];
  }
  if (lower === "xmp.gpano_dimension_mismatch") {
    return ["Re-export the panorama so GPano dimensions match the actual image size.", "Avoid editing image dimensions after export without rewriting metadata."];
  }
  if (lower === "icc.missing") {
    return ["Embed an ICC profile when exporting this file.", "Check the compatibility outputs notes for expected profile behavior."];
  }
  if (lower.startsWith("tiff.")) {
    return ["Re-export the TIFF so strip/tile bookkeeping tags are written consistently.", "Run validation again after export to confirm container integrity."];
  }
  if (lower.startsWith("exr.")) {
    return ["Re-export the EXR with a single header and chromaticities metadata.", "Use the validation checklist to confirm header requirements."];
  }
  if (lower.includes("pto") || lower.includes("pts") || lower.includes("panotools") || kind === "pto" || kind === "pts") {
    return ["Compare the file against the supported interop subset in the compatibility matrix.", "Round-trip through a supported PTGui/Hugin subset before retrying import."];
  }
  return ["Review the validation checklist for this category.", "Fix the reported issue and rerun validation."];
}

export function DiagnosticsCenter(props: { onOpenHelp: (helpId: string) => void }) {
  const tr = useTr();
  const [error, setError] = React.useState<string | null>(null);
  const [reportPath, setReportPath] = React.useState<string | null>(null);
  const [report, setReport] = React.useState<ValidationReport | null>(null);
  const [query, setQuery] = React.useState<string>("");
  const [severity, setSeverity] = React.useState<"all" | "error" | "warning">("all");
  const [copied, setCopied] = React.useState<string | null>(null);

  const files = safeArray<ValidationFileReport>(report?.files);
  const q = query.trim().toLowerCase();
  const issueItems = files.flatMap((file) => {
    const path = normalizePath(String(file?.path ?? ""));
    const kind = String(file?.kind ?? "");
    return safeArray<ValidationIssue>(file?.issues).map((issue) => {
      const code = String(issue?.code ?? "");
      const message = String(issue?.message ?? "");
      return {
        path,
        kind,
        severity: String(issue?.severity ?? ""),
        code,
        message,
        category: categoryForIssue(code, kind),
        helpId: helpIdForIssue(code, kind),
        nextSteps: nextStepsForIssue(code, kind),
      } satisfies ValidationIssueItem;
    });
  });
  const filtered = issueItems.filter((item) => {
    const hasSeverity = severity === "all" ? true : item.severity === severity;
    if (!hasSeverity) return false;
    if (!q) return true;
    const hay = JSON.stringify(item).toLowerCase();
    return hay.includes(q);
  });
  const grouped = filtered.reduce<Record<string, ValidationIssueItem[]>>((acc, item) => {
    acc[item.category] = acc[item.category] ?? [];
    acc[item.category].push(item);
    return acc;
  }, {});
  const categoryNames = Object.keys(grouped).sort((a, b) => a.localeCompare(b));

  return (
    <div className="as-stack as-utility-surface">
      <div className="as-utility-page-header flex flex-wrap items-start justify-end gap-3">
        <div className="flex flex-wrap gap-2">
          <button className="btn btn-sm" onClick={() => props.onOpenHelp("help.compatibility_matrix")}>
            {tr("Compatibility matrix")}
          </button>
          <button
            className="btn btn-sm btn-primary"
            onClick={async () => {
              setError(null);
              setCopied(null);
              try {
                const picked = await appInvoke<string[]>("dialog_open_files", {
                  title: tr("Open validation report"),
                  multiple: false,
                  filters: [{ name: "JSON", extensions: ["json"] }],
                });
                const p = picked[0] ?? null;
                if (!p) return;
                const text = await appInvoke<string>("read_text_file", { path: p, max_bytes: 8 * 1024 * 1024 });
                const parsed = JSON.parse(text) as ValidationReport;
                setReportPath(p);
                setReport(parsed);
              } catch (error: unknown) {
                setError(String(error));
              }
            }}
          >
            {tr("Open validation report")}
          </button>
        </div>
      </div>

      {error ? <pre className="as-status-note as-status-error whitespace-pre-wrap">{error}</pre> : null}
      {copied ? <div className="as-status-note as-status-success">{copied}</div> : null}

      <div className="as-panel">
        <div className="as-panel-body space-y-4">
          <div className="text-sm font-semibold">{tr("Validation report viewer")}</div>

          {report ? (
            <>
              <div className="text-sm text-base-content/80">
                <div className="font-semibold">
                  {tr("Report")}: {reportPath ? normalizePath(reportPath) : ""}
                </div>
                <div className="mt-1 text-sm text-base-content/60">
                  {tr("Files")}: {String(report?.summary?.files_total ?? files.length)} · {tr("OK")}: {String(report?.summary?.files_ok ?? "")}
                  {typeof report?.summary?.errors === "number" ? ` · ${tr("Errors")}: ${report.summary.errors}` : ""}
                  {typeof report?.summary?.warnings === "number" ? ` · ${tr("Warnings")}: ${report.summary.warnings}` : ""}
                </div>
              </div>

              <div className="flex flex-wrap items-center gap-3">
                <input
                  aria-label="validation-search"
                  className="input input-bordered input-sm w-full max-w-xs"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={tr("Search category/path/code/message…")}
                />
                <select
                  className="select select-bordered select-sm"
                  aria-label="validation-severity"
                  value={severity}
                  onChange={(e) => setSeverity(e.target.value as "all" | "error" | "warning")}
                >
                  <option value="all">{tr("All")}</option>
                  <option value="error">{tr("Errors")}</option>
                  <option value="warning">{tr("Warnings")}</option>
                </select>
                <button
                  className="btn btn-sm"
                  onClick={async () => {
                    try {
                      await copyTextToClipboard(JSON.stringify(report, null, 2));
                      setCopied(tr("Copied report JSON to clipboard."));
                    } catch {
                      setCopied(tr("Copy failed."));
                    }
                  }}
                >
                  {tr("Copy JSON")}
                </button>
                <button className="btn btn-sm btn-outline" onClick={() => props.onOpenHelp("help.compatibility_validation")}>
                  {tr("Validation checklist")}
                </button>
              </div>

              <div className="border-t border-base-300 pt-4">
                <div className="text-sm font-semibold">{tr("Issues by category")}</div>
                <div className="mt-1 text-sm text-base-content/60">
                  {tr("Each issue keeps the original file path plus suggested next steps you can copy or share with support.")}
                </div>
                <div className="mt-3 grid gap-3">
                  {categoryNames.map((category) => (
                    <div key={category} className="rounded-box border border-base-300 bg-base-100 p-3">
                      <div className="text-sm font-semibold">{category}</div>
                      <div className="mt-1 text-xs text-base-content/60">
                        {grouped[category].length} {tr("issues")}
                      </div>
                      <div className="mt-3 grid gap-2">
                        {grouped[category].slice(0, 40).map((item, idx) => {
                          const isErr = item.severity === "error";
                          return (
                            <div key={`${category}:${item.path}:${item.code}:${idx}`} className="rounded-box border border-base-300 bg-base-200/40 p-3">
                              <div className={isErr ? "text-sm font-semibold text-error" : "text-sm font-semibold text-warning"}>
                                {item.severity.toUpperCase()} {item.code ? `· ${item.code}` : ""}
                              </div>
                              <div className="mt-2 break-all text-sm">{item.path || tr("(unknown path)")}</div>
                              <div className="mt-1 text-xs text-base-content/60">{item.kind}</div>
                              <div className="mt-2 whitespace-pre-wrap text-sm text-base-content/80">{item.message}</div>
                              <div className="mt-3 grid gap-1 text-sm text-base-content/75">
                                <div className="font-semibold">{tr("Suggested next steps")}</div>
                                {item.nextSteps.map((step) => (
                                  <div key={step}>- {step}</div>
                                ))}
                              </div>
                              <div className="mt-3 flex flex-wrap gap-2">
                                <button
                                  className="btn btn-xs"
                                  onClick={async () => {
                                    try {
                                      await copyText(item.path);
                                      setCopied(tr("Copied path."));
                                    } catch {
                                      setCopied(tr("Copy failed."));
                                    }
                                  }}
                                >
                                  {tr("Copy path")}
                                </button>
                                <button
                                  className="btn btn-xs"
                                  onClick={async () => {
                                    try {
                                      await copyText(`${item.path}\n${item.severity} ${item.code}: ${item.message}`);
                                      setCopied(tr("Copied issue."));
                                    } catch {
                                      setCopied(tr("Copy failed."));
                                    }
                                  }}
                                >
                                  {tr("Copy issue")}
                                </button>
                                <button className="btn btn-xs btn-outline" onClick={() => props.onOpenHelp(item.helpId)}>
                                  {tr("Compatibility notes")}
                                </button>
                              </div>
                            </div>
                          );
                        })}
                      </div>
                    </div>
                  ))}
                  {filtered.length === 0 ? <div className="text-sm text-base-content/60">{tr("No issues match the current filters.")}</div> : null}
                </div>
              </div>
            </>
          ) : (
            <div className="text-sm text-base-content/60">{tr("No report loaded.")}</div>
          )}
        </div>
      </div>
    </div>
  );
}
