import React from "react";
import type { TrFn } from "./types";

export const ReimportWizardSection = React.memo(function ReimportWizardSection(props: {
  tr: TrFn;
  reimportMode: "handoff" | "layers";
  setReimportMode: (value: "handoff" | "layers") => void;
  handoffManifestPath: string;
  setHandoffManifestPath: (value: string) => void;
  handoffEditedPath: string;
  setHandoffEditedPath: (value: string) => void;
  layersDir: string;
  setLayersDir: (value: string) => void;
  applyEditor: boolean;
  setApplyEditor: (value: boolean) => void;
  ingestLayers: boolean;
  setIngestLayers: (value: boolean) => void;
  ingestMasks: boolean;
  setIngestMasks: (value: boolean) => void;
  canApplyReimport: boolean;
  previewReport: unknown | null;
  onPickManifest: () => void;
  onPickEdited: () => void;
  onPickLayersDir: () => void;
  onExportPhotoshopBridge: () => void;
  onPreviewReimport: () => void;
  onApplyReimport: () => void;
}) {
  return (
    <div className="as-panel">
      <div className="as-panel-body space-y-3">
        <div className="text-sm font-semibold">{props.tr("Reimport wizard")}</div>
        <select
          className="select select-bordered select-sm w-full max-w-xl"
          value={props.reimportMode}
          onChange={(e) => props.setReimportMode(e.target.value as "handoff" | "layers")}
        >
          <option value="handoff">{props.tr("Single output handoff")}</option>
          <option value="layers">{props.tr("Layered export")}</option>
        </select>
        {props.reimportMode === "handoff" ? (
          <>
            <div className="flex flex-wrap gap-2">
              <button className="btn btn-sm" onClick={props.onPickManifest}>
                {props.tr("Pick manifest")}
              </button>
              <button className="btn btn-sm" onClick={props.onPickEdited}>
                {props.tr("Pick edited file")}
              </button>
            </div>
            <input
              className="input input-bordered input-sm w-full max-w-xl"
              value={props.handoffManifestPath}
              onChange={(e) => props.setHandoffManifestPath(e.target.value)}
              placeholder="/path/to/handoff.json"
            />
            <input
              className="input input-bordered input-sm w-full max-w-xl"
              value={props.handoffEditedPath}
              onChange={(e) => props.setHandoffEditedPath(e.target.value)}
              placeholder={props.tr("Optional edited file override")}
            />
          </>
        ) : (
          <>
            <div className="flex flex-wrap gap-2">
              <button className="btn btn-sm" onClick={props.onPickLayersDir}>
                {props.tr("Pick layers folder")}
              </button>
              <button
                className="btn btn-sm btn-outline"
                onClick={props.onExportPhotoshopBridge}
                disabled={!props.layersDir}
              >
                {props.tr("Write Photoshop bridge")}
              </button>
            </div>
            <input
              className="input input-bordered input-sm w-full max-w-xl"
              value={props.layersDir}
              onChange={(e) => props.setLayersDir(e.target.value)}
              placeholder="/path/to/layers_export"
            />
            <label className="label cursor-pointer justify-start gap-3 p-0">
              <input
                className="checkbox checkbox-sm"
                type="checkbox"
                checked={props.ingestLayers}
                onChange={(e) => props.setIngestLayers(e.target.checked)}
              />
              <span className="label-text text-sm text-base-content/75">
                {props.tr("Ingest edited layers as patches")}
              </span>
            </label>
            <label className="label cursor-pointer justify-start gap-3 p-0">
              <input
                className="checkbox checkbox-sm"
                type="checkbox"
                checked={props.ingestMasks}
                onChange={(e) => props.setIngestMasks(e.target.checked)}
              />
              <span className="label-text text-sm text-base-content/75">
                {props.tr("Ingest edited masks")}
              </span>
            </label>
          </>
        )}
        <label className="label cursor-pointer justify-start gap-3 p-0">
          <input
            className="checkbox checkbox-sm"
            type="checkbox"
            checked={props.applyEditor}
            onChange={(e) => props.setApplyEditor(e.target.checked)}
          />
          <span className="label-text text-sm text-base-content/75">
            {props.tr("Apply editor transform from export if needed")}
          </span>
        </label>
        <div className="flex flex-wrap gap-2">
          <button className="btn btn-sm btn-outline" onClick={props.onPreviewReimport}>
            {props.tr("Preview mapping")}
          </button>
          <button
            className="btn btn-sm btn-primary"
            onClick={props.onApplyReimport}
            disabled={!props.canApplyReimport}
          >
            {props.tr("Apply reimport")}
          </button>
        </div>
        {!props.canApplyReimport ? (
          <div className="text-sm text-base-content/60">
            {props.tr(
              "Run Preview mapping after changing inputs before applying the reimport."
            )}
          </div>
        ) : null}
        {props.previewReport ? (
          <pre className="as-prose-pre max-h-56 text-xs">
            {JSON.stringify(props.previewReport, null, 2)}
          </pre>
        ) : null}
      </div>
    </div>
  );
});
