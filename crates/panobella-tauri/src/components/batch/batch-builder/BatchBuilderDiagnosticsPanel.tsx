import React from "react";
import type { BuilderPlan, TrFn } from "./types";

export const BatchBuilderDiagnosticsPanel = React.memo(
  function BatchBuilderDiagnosticsPanel(props: {
    tr: TrFn;
    plan: BuilderPlan;
    selectedGroupId: string | null;
  }) {
    const { tr, plan, selectedGroupId } = props;

    if (!plan.diagnostics?.events?.length) return null;

    return (
      <div className="as-panel mt-3">
        <div className="as-panel-body">
          <div className="text-sm font-semibold">{tr("Explanations")}</div>
          <div className="text-base-content/60 mt-1 text-sm">
            {tr("Diagnostic events explain why images were grouped, skipped, or left unassigned.")}
          </div>
          <pre aria-label="grouping-diagnostics" className="as-prose-pre mt-3 max-h-60 text-xs">
            {JSON.stringify(
              plan.diagnostics.events
                .filter((event) => !selectedGroupId || event.group_id === selectedGroupId)
                .slice(0, 200),
              null,
              2,
            )}
          </pre>
        </div>
      </div>
    );
  },
);
