import React from "react";
import type { TrFn } from "./types";

export const BatchBuilderManifestPanel = React.memo(function BatchBuilderManifestPanel(props: {
  tr: TrFn;
  onExport: () => void;
  onImport: () => void;
}) {
  const { tr, onExport, onImport } = props;

  return (
    <div className="as-panel">
      <div className="as-panel-body">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <div className="text-sm font-semibold">{tr("Manifest")}</div>
            <div className="text-base-content/60 mt-1 text-sm">
              {tr(
                "Export a stable manifest for reproducibility, review, or support bundles. Imports stay strict so overrides are never reinterpreted silently.",
              )}
            </div>
          </div>
          <div className="flex flex-wrap gap-2">
            <button className="btn btn-sm" onClick={onExport}>
              {tr("Export")}
            </button>
            <button className="btn btn-sm btn-outline" onClick={onImport}>
              {tr("Import")}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
});
