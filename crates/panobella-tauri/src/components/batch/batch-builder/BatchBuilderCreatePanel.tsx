import React from "react";
import type { TrFn } from "./types";

export const BatchBuilderCreatePanel = React.memo(function BatchBuilderCreatePanel(props: {
  tr: TrFn;
  onCreate: () => void;
}) {
  const { tr, onCreate } = props;

  return (
    <div className="as-panel mt-3">
      <div className="as-panel-body">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <div className="text-sm font-semibold">{tr("Batch output")}</div>
            <div className="text-base-content/60 mt-1 text-sm">
              {tr(
                "Write per-group projects and a resumable batch queue from the manifest you reviewed here.",
              )}
            </div>
          </div>
          <button
            className="btn btn-sm btn-primary"
            onClick={onCreate}
            aria-label="batch-builder-create"
          >
            {tr("Build batch queue")}
          </button>
        </div>
      </div>
    </div>
  );
});
