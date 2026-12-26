import React from "react";
import appIconUrl from "../../../src-tauri/icons/icon.svg";
import { appInvoke } from "../../app/runtime";
import { useTr } from "../../i18n";
import { PtButton } from "../widgets/PtButton";
import { PtWindow, type PtWindowProps } from "../widgets/PtWindow";

/**
 * About dialog: app icon, product name + version,
 * links, scrollable third-party acknowledgments, License info… + OK.
 * Supersedes the E1-era `AboutWindow` stub.
 *
 * The version is injected from `src-tauri/tauri.conf.json` at build time
 * (vite `define`), so the dialog cannot drift from the packaged version.
 */

declare const __APP_VERSION__: string;

/** Short, paraphrased acknowledgments for the major bundled libraries. */
const ACKNOWLEDGMENTS: Array<{ name: string; text: string }> = [
  {
    name: "Rust",
    text: "The core engine, pipeline and desktop shell are written in Rust (dual MIT/Apache-2.0 licensed toolchain and crates).",
  },
  {
    name: "image / png / jpeg / tiff / exr",
    text: "Image decoding and encoding for every supported input and output format (Apache-2.0/MIT/BSD-family licenses).",
  },
  {
    name: "wgpu",
    text: "Optional GPU acceleration for warp/blend kernels (MIT/Apache-2.0).",
  },
  {
    name: "React",
    text: "The user interface is built with React (MIT).",
  },
  {
    name: "Tauri",
    text: "The desktop shell, IPC and packaging are built on Tauri v2 (MIT/Apache-2.0).",
  },
  {
    name: "Playwright",
    text: "End-to-end browser testing (Apache-2.0).",
  },
];

type CrashReportSummary = { file: string; created_at: string; message: string };

/** "Copy report": newest local crash report, clipboard-ready.
 * The row used to disappear entirely when no crash reports
 * existed, hiding the feature — it now shows a muted empty state instead. */
function CrashReportRow() {
  const tr = useTr();
  const [reports, setReports] = React.useState<CrashReportSummary[] | null>(null);
  const [status, setStatus] = React.useState<string | null>(null);

  React.useEffect(() => {
    let canceled = false;
    appInvoke<CrashReportSummary[]>("crash_reports_recent")
      .then((recent) => {
        if (!canceled) setReports(recent);
      })
      .catch(() => {
        if (!canceled) setReports([]);
      });
    return () => {
      canceled = true;
    };
  }, []);

  if (reports === null) return null;
  if (reports.length === 0) {
    return (
      <div className="pt-about-crash" data-testid="crash-report-row">
        <span className="pt-about-ack-label">{tr("No crash reports recorded.")}</span>
      </div>
    );
  }
  const latest = reports[0];

  const copyLatest = async () => {
    try {
      const content = await appInvoke<string>("crash_report_read", { file: latest.file });
      await navigator.clipboard.writeText(content);
      setStatus(tr("Copied."));
    } catch (error) {
      setStatus(String(error));
    }
  };

  return (
    <div className="pt-about-crash" data-testid="crash-report-row">
      <span className="pt-about-ack-label">
        {tr("The app recorded {count} local crash report(s). The newest is from {created}:", {
          count: String(reports.length),
          created: latest.created_at,
        })}
      </span>{" "}
      <PtButton onClick={() => void copyLatest()}>{tr("Copy crash report")}</PtButton>
      {status ? (
        <span className="pt-about-copy" role="status">
          {status}
        </span>
      ) : null}
    </div>
  );
}

export function AboutDialog(props: {
  frame: PtWindowProps["frame"];
  topZ: number;
  onFocus: () => void;
  onClose: () => void;
  onMove: (x: number, y: number) => void;
  onResize: (width: number, height: number) => void;
}) {
  const tr = useTr();
  const version = typeof __APP_VERSION__ === "string" ? __APP_VERSION__ : "0.0.0";
  return (
    <PtWindow
      id="about"
      title={tr("About")}
      frame={props.frame}
      topZ={props.topZ}
      onFocus={props.onFocus}
      onClose={props.onClose}
      onMove={props.onMove}
      onResize={props.onResize}
    >
      <div className="pt-about" data-testid="about-dialog">
        <div className="pt-about-header">
          {/* Decorative: the same canonical icon.svg the platform bundles embed. */}
          <img className="pt-about-icon" src={appIconUrl} alt="" aria-hidden="true" />
          <div>
            <div className="pt-about-headline">AuraStitch</div>
            <div className="pt-about-version">{tr("Version {version}", { version })}</div>
          </div>
        </div>
        <div className="pt-about-copy">
          {tr(
            "Copyright © 2024 - 2026 the AuraStitch project. Free software under the GNU GPL, version 3 or later.",
          )}
        </div>
        <div className="pt-about-links">
          <span>{tr("Documentation & support:")}</span>{" "}
          <a
            className="pt-link"
            href="https://github.com/fsx8/aurastitch"
            target="_blank"
            rel="noreferrer"
          >
            github.com/fsx8/aurastitch
          </a>
        </div>

        <div className="pt-about-ack-label">
          {tr("Acknowledgements and third party license information:")}
        </div>
        <div
          className="pt-about-ack"
          role="region"
          aria-label={tr("Acknowledgements")}
          tabIndex={0}
        >
          {ACKNOWLEDGMENTS.map((entry) => (
            <p key={entry.name}>
              <strong>{entry.name}</strong>
              <br />
              {entry.text}
            </p>
          ))}
        </div>

        <CrashReportRow />
        <div className="pt-about-buttons">
          <PtButton disabled title={tr("License texts ship with a distribution.")}>
            {tr("License info...")}
          </PtButton>
          <PtButton variant="default" onClick={props.onClose}>
            {tr("OK")}
          </PtButton>
        </div>
      </div>
    </PtWindow>
  );
}
