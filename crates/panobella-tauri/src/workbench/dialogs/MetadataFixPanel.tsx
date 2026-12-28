import React from "react";
import type { PanobellaProjectV1, MetadataFixPreviewResponse } from "../../app/types";
import type { I18nVars } from "../../i18n";
import { InlineWarning } from "../widgets/InlineWarning";

export function MetadataFixPanel(props: {
  tr: (s: string, vars?: I18nVars) => string;
  project: PanobellaProjectV1;
  metadataFixPath: string;
  metadataFixPreview: MetadataFixPreviewResponse | null;
  onPickMetadataFixPath: () => void;
  onPreviewMetadata: () => void;
  onApplyMetadata: () => void;
}) {
  const { tr, project, metadataFixPath, metadataFixPreview } = props;
  const metadataFixReady = metadataFixPath.trim().length > 0;
  const canApply = metadataFixReady && metadataFixPreview != null;

  return (
    <div className="as-panel as-panel-soft mt-4">
      <div className="as-panel-body">
        <div className="text-sm font-semibold">{tr("Metadata repair")}</div>
        <InlineWarning
          className="mt-3"
          message={tr("Metadata fix applies to an existing export only")}
        />
        <div className="as-field mt-3">
          <span>{tr("Existing output path:")}</span>
          <div className="flex gap-2">
            <input
              aria-label="fix-metadata-path"
              className="input input-bordered w-full"
              value={metadataFixPath}
              readOnly
              placeholder={tr("/path/to/export.jpg or /path/to/export.tiff")}
            />
            <button className="btn btn-outline" onClick={props.onPickMetadataFixPath}>
              {tr("Choose...")}
            </button>
          </div>
        </div>
        <div className="text-base-content/70 mt-3 text-sm">
          {tr("Preview values")}: {tr("heading")}{" "}
          {project.metadata?.heading_deg ?? tr("(keep existing)")}; {tr("pitch")}{" "}
          {project.metadata?.pitch_deg ?? tr("(keep existing)")}; {tr("roll")}{" "}
          {project.metadata?.roll_deg ?? tr("(keep existing)")}; {tr("GPS")}{" "}
          {project.metadata?.gps
            ? `${project.metadata.gps.lat_deg}, ${project.metadata.gps.lon_deg}`
            : tr("(keep existing)")}
        </div>
        <div className="mt-3 flex gap-2">
          <button
            className="btn btn-sm"
            onClick={props.onPreviewMetadata}
            disabled={!metadataFixReady}
          >
            {tr("Preview metadata change")}
          </button>
          <button
            className="btn btn-sm btn-primary"
            onClick={props.onApplyMetadata}
            disabled={!canApply}
          >
            {tr("Apply previewed change")}
          </button>
        </div>
        {!canApply && metadataFixReady ? (
          <div className="text-base-content/55 mt-2 text-xs">
            {tr("Preview must succeed before Apply is enabled.")}
          </div>
        ) : null}

        {metadataFixPreview ? (
          <div className="mt-4 grid gap-3">
            <div className="text-base-content/70 text-sm">
              {tr("Backup")}: {metadataFixPreview.backup_path}
            </div>
            <div className="grid gap-3 md:grid-cols-2">
              {[
                { title: tr("Current file metadata"), summary: metadataFixPreview.current },
                { title: tr("Will write"), summary: metadataFixPreview.target },
              ].map(({ title, summary }) => (
                <div key={title} className="rounded-box border-base-300 bg-base-200/40 border p-3">
                  <div className="text-sm font-semibold">{title}</div>
                  <div className="text-base-content/60 mt-2 text-sm">
                    {tr("Format")}: {summary.format}; {tr("Size")}: {summary.image_width ?? "?"}x
                    {summary.image_height ?? "?"}
                  </div>
                  <div className="text-base-content/60 mt-1 text-sm">
                    {tr("Photo Sphere")}: {summary.photosphere_equirect ? tr("yes") : tr("no")}
                  </div>
                  <div className="text-base-content/60 mt-1 text-sm">
                    {tr("Heading/Pitch/Roll")}: {summary.heading_deg ?? "-"} /{" "}
                    {summary.pitch_deg ?? "-"} / {summary.roll_deg ?? "-"}
                  </div>
                  <div className="text-base-content/60 mt-1 text-sm">
                    {tr("GPS")}:{" "}
                    {summary.gps
                      ? `${summary.gps.lat_deg}, ${summary.gps.lon_deg}${summary.gps.alt_m != null ? ` @ ${summary.gps.alt_m} m` : ""}`
                      : "-"}
                  </div>
                </div>
              ))}
            </div>
          </div>
        ) : null}
      </div>
    </div>
  );
}
