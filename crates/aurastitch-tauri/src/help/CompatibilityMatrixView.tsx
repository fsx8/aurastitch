import React from "react";
import { useTr } from "../i18n";

type CompatibilityMatrixReleaseV1 = {
  app_version?: string;
  status?: string;
  outputs?: {
    formats?: string[];
    legacy_formats?: string[];
  };
  interop?: {
    panotools?: {
      formats?: string[];
      ptgui_versions?: string[];
      hugin_versions?: string[];
      supported_subset_v1?: {
        notes?: string[];
      } | null;
    };
  };
  validation?: {
    cli_command?: string;
    report_schema?: string;
    checks?: string[];
  };
};

type CompatibilityMatrixV1 = {
  schema_version?: number;
  releases?: CompatibilityMatrixReleaseV1[];
};

function safeArray<T>(value: unknown): T[] {
  return Array.isArray(value) ? (value as T[]) : [];
}

function stringifyForSearch(value: unknown): string {
  try {
    return JSON.stringify(value).toLowerCase();
  } catch {
    return String(value ?? "").toLowerCase();
  }
}

export function CompatibilityMatrixView(props: { jsonText: string }) {
  const tr = useTr();
  const [query, setQuery] = React.useState("");
  const parsed = React.useMemo(() => {
    try {
      return JSON.parse(props.jsonText) as CompatibilityMatrixV1;
    } catch {
      return null;
    }
  }, [props.jsonText]);

  if (!parsed) {
    return (
      <div className="text-error text-sm whitespace-pre-wrap">
        {tr("Failed to parse compatibility matrix JSON.")}
      </div>
    );
  }

  const releases = safeArray<CompatibilityMatrixReleaseV1>(parsed.releases);
  const q = query.trim().toLowerCase();
  const filtered = q ? releases.filter((r) => stringifyForSearch(r).includes(q)) : releases;

  return (
    <div>
      <div className="mb-3 flex items-center justify-between gap-3">
        <div>
          <div className="text-sm font-semibold">{tr("Compatibility Matrix")}</div>
          <div className="text-base-content/60 mt-1 text-sm">
            {tr("Search across outputs, interop, and validation notes.")}
          </div>
        </div>
        <input
          aria-label="compat-search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={tr("Search…")}
          className="input input-bordered input-sm w-[220px]"
        />
      </div>

      <div id="compat-outputs" className="mt-1.5">
        <div className="text-sm font-semibold">{tr("Outputs")}</div>
        <div className="text-base-content/60 mt-1 text-sm">
          {tr("Supported output formats and metadata expectations.")}
        </div>
        <div className="as-table-wrap mt-2.5">
          <table className="table-zebra table text-sm">
            <thead>
              <tr>
                <th>{tr("App")}</th>
                <th>{tr("Status")}</th>
                <th>{tr("Formats")}</th>
                <th>{tr("Legacy")}</th>
              </tr>
            </thead>
            <tbody>
              {filtered.map((r, idx) => {
                const outputs = r?.outputs ?? {};
                const formats = safeArray<string>(outputs.formats).join(", ");
                const legacy = safeArray<string>(outputs.legacy_formats).join(", ");
                return (
                  <tr key={idx}>
                    <td className="align-top">{String(r?.app_version ?? "")}</td>
                    <td className="align-top">{String(r?.status ?? "")}</td>
                    <td className="align-top">{formats || "(none)"}</td>
                    <td className="align-top">{legacy || "(none)"}</td>
                  </tr>
                );
              })}
              {filtered.length === 0 ? (
                <tr>
                  <td colSpan={4} className="text-base-content/60">
                    {tr("No matching rows.")}
                  </td>
                </tr>
              ) : null}
            </tbody>
          </table>
        </div>
      </div>

      <div id="compat-interop" className="mt-4.5">
        <div className="text-sm font-semibold">{tr("Interop")}</div>
        <div className="text-base-content/60 mt-1 text-sm">
          {tr("Third-party interchange notes (PanoTools, PTGui, Hugin).")}
        </div>
        <div className="mt-2.5 grid gap-2.5">
          {filtered.map((r, idx) => {
            const pano = r?.interop?.panotools ?? {};
            const formats = safeArray<string>(pano.formats).join(", ");
            const ptgui = safeArray<string>(pano.ptgui_versions).join(", ");
            const hugin = safeArray<string>(pano.hugin_versions).join(", ");
            const subset = pano.supported_subset_v1 ?? null;
            const notes = safeArray<string>(subset?.notes).join("\n");
            return (
              <div key={idx} className="rounded-box border-base-300 bg-base-100 border p-3">
                <div className="text-sm font-semibold">
                  {tr("Release {v}", { v: String(r?.app_version ?? "") })}
                </div>
                <div className="text-base-content/60 mt-1.5 text-sm">
                  {tr("PanoTools formats")}: {formats || "(none)"}
                </div>
                <div className="text-base-content/60 mt-1 text-sm">
                  {tr("PTGui")}: {ptgui || "(none)"} · {tr("Hugin")}: {hugin || "(none)"}
                </div>
                {notes ? (
                  <pre className="border-base-300 bg-base-200 mt-2 rounded-lg border p-2 text-xs whitespace-pre-wrap">
                    {notes}
                  </pre>
                ) : null}
              </div>
            );
          })}
        </div>
      </div>

      <div id="compat-validation" className="mt-4.5">
        <div className="text-sm font-semibold">{tr("Validation")}</div>
        <div className="text-base-content/60 mt-1 text-sm">
          {tr("How to validate outputs and what is checked.")}
        </div>
        <div className="mt-2.5 grid gap-2.5">
          {filtered.map((r, idx) => {
            const validation = r?.validation ?? {};
            const checks = safeArray<string>(validation.checks);
            return (
              <div key={idx} className="rounded-box border-base-300 bg-base-100 border p-3">
                <div className="text-sm font-semibold">
                  {tr("Release {v}", { v: String(r?.app_version ?? "") })}
                </div>
                <div className="text-base-content/60 mt-1.5 text-sm">
                  {tr("CLI")}: {String(validation.cli_command ?? "")}
                </div>
                <div className="text-base-content/60 mt-1 text-sm">
                  {tr("Report schema")}: {String(validation.report_schema ?? "")}
                </div>
                {checks.length ? (
                  <div className="mt-2 text-sm">
                    <div className="mb-1.5 text-sm font-semibold">{tr("Checks")}</div>
                    <div className="grid gap-1">
                      {checks.map((c, i) => (
                        <div key={i} className="text-base-content/75">
                          - {c}
                        </div>
                      ))}
                    </div>
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}
